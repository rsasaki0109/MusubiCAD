"""Render docs/assets/difference-montage/montage.gif: what MusubiCAD does differently.

Everything shown is produced while this script runs. It makes a temporary Git
repository holding a copy of the actuator example, both as MusubiCAD source and
as an exported STEP file, applies the same edits on branches, and draws the real
results:

1. a material diff (`musubicad preview --compare`);
2. a Git merge of two branches of one part, next to the same merge of the
   STEP files;
3. a semantic conflict (`musubicad conflicts`);
4. a refused edit, with the source checked byte for byte;
5. the six-axis arm moving, and its URDF export.

Every number on screen is read from command output. A result that no longer
supports its caption stops the script. manifest.json records the facts.

    cargo build --release -p opencad-cli
    python docs/assets/generate-difference-montage.py --musubicad target/release/musubicad

Needs Git, Pillow and the DejaVu fonts. No GPU. No checked-in example is written.
"""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from PIL import Image, ImageChops, ImageDraw, ImageFont, ImageSequence

ASSETS = Path(__file__).resolve().parent
REPO = ASSETS.parent.parent
OUTPUT = ASSETS / "difference-montage"
ACTUATOR = REPO / "examples" / "robot_joint_actuator.ocad.d"
ARM = REPO / "examples" / "six_axis_arm.ocad.d"
FONTS = Path("/usr/share/fonts/truetype/dejavu")
MAX_BYTES = 4_000_000

SIZE = (1200, 675)
STAGE = (40, 112, 1120, 402)  # x, y, w, h of the pictures
PAPER = (246, 248, 251)  # `preview --style plain` background
INK, TEXT, DIM = (17, 23, 34), (231, 237, 247), (140, 151, 170)
GOOD, BAD, ACCENT = (94, 214, 141), (255, 120, 112), (109, 213, 255)

HUB = {"upper_hub_height": "56 mm", "upper_hub_diameter": "60 mm"}
MOUNTS = {"mounting_ear_height": "32 mm", "bolt_hole_diameter": "9 mm"}
RIVAL = {"upper_hub_height": "20 mm"}
BREAKING = {"shaft_diameter": "100 mm"}
ARM_CAPTION_PX = 170
GROWTH_MM = [(32 + 3 * i, 52 + i) for i in range(9)]  # hub height, diameter
SCENES = ["Diff", "Merge", "Conflict", "Refuse", "Simulate"]


def font(size: int, bold: bool = False, mono: bool = False) -> ImageFont.FreeTypeFont:
    name = "DejaVuSans" + ("Mono" if mono else "") + ("-Bold" if bold else "")
    return ImageFont.truetype(str(FONTS / f"{name}.ttf"), size)


def require(condition: bool, message: str) -> None:
    if not condition:
        raise SystemExit(f"the montage caption no longer holds: {message}")


def tree_hash(root: Path) -> str:
    digest = hashlib.sha256()
    for path in sorted(p for p in root.rglob("*") if p.is_file()):
        digest.update(path.relative_to(root).as_posix().encode() + b"\0" + path.read_bytes())
    return digest.hexdigest()


class Lab:
    """A temporary Git repository with the part as source and as STEP."""

    def __init__(self, musubicad: str, work: Path) -> None:
        self.cli, self.work, self.repo = musubicad, work, work / "repo"
        self.base = work / "base.ocad.d"
        self.env = os.environ | {
            "PATH": f"{Path(musubicad).parent}{os.pathsep}{os.environ['PATH']}",
            "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_AUTHOR_NAME": "demo", "GIT_AUTHOR_EMAIL": "demo@example.com",
            "GIT_COMMITTER_NAME": "demo", "GIT_COMMITTER_EMAIL": "demo@example.com",
        }
        shutil.copytree(ACTUATOR, self.base)
        shutil.copytree(ACTUATOR, self.repo / "part.ocad.d")
        self.git("init", "-q", "-b", "main")
        self.musubicad("merge-driver", "install")
        (self.repo / ".gitattributes").write_text(
            "*.ocad.d/*.json merge=musubicad\n*.ocad.d/graph/*.json merge=musubicad\n")
        self.commit("base")

    def run(self, *command: str, ok: bool | None = True) -> subprocess.CompletedProcess[str]:
        result = subprocess.run(command, cwd=self.repo, env=self.env, text=True, capture_output=True)
        if ok is not None and (result.returncode == 0) != ok:
            raise SystemExit(f"unexpected exit {result.returncode}: {command}\n{result.stderr}")
        return result

    def git(self, *args: str, ok: bool | None = True) -> str:
        return self.run("git", *args, ok=ok).stdout

    def musubicad(self, *args: str, ok: bool | None = True) -> subprocess.CompletedProcess[str]:
        return self.run(self.cli, *args, ok=ok)

    def patch(self, document: Path, changes: dict[str, str], ok: bool = True) -> str:
        patch = document.parent / f"{document.name}.patch.json"
        patch.write_text(json.dumps({"intent": "montage edit", "operations": [
            {"type": "set_parameter", "id": f"param:{name}", "expr": expr}
            for name, expr in changes.items()]}))
        result = self.musubicad("patch", str(document), str(patch), ok=ok)
        patch.unlink()
        return result.stdout + result.stderr

    def commit(self, message: str) -> None:
        self.musubicad("export", "part.ocad.d", "part.step")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", message)

    def branch(self, name: str, changes: dict[str, str]) -> None:
        self.git("checkout", "-q", "-b", name, "main")
        self.patch(self.repo / "part.ocad.d", changes)
        self.commit(name)

    def variant(self, name: str, changes: dict[str, str]) -> Path:
        path = self.work / f"{name}.ocad.d"
        shutil.copytree(self.base, path)
        self.patch(path, changes)
        return path

    def compare(self, document: Path) -> tuple[Image.Image, dict[str, float]]:
        """Material diff against the base part, and its volumes in mm³."""
        png = self.work / f"{document.parent.name}-{document.name}.png"
        out = self.musubicad("preview", str(document), str(png), "--compare", str(self.base),
                             "--width", "1200", "--height", "900").stdout
        volumes = re.search(r"added ([\d.]+) mm³, removed ([\d.]+) mm³, unchanged ([\d.]+) mm³", out)
        require(volumes is not None, "preview --compare reports volumes")
        return trim(Image.open(png)), dict(zip(("added", "removed", "unchanged"), map(float, volumes.groups())))


def trim(image: Image.Image) -> Image.Image:
    """The part without its flat background."""
    image = image.convert("RGB")
    box = ImageChops.difference(image, Image.new("RGB", image.size, image.getpixel((0, 0)))).getbbox()
    return image.crop(box)


def mm3(value: float) -> str:
    return f"{value:,.0f} mm³"


def collect(lab: Lab) -> tuple[dict, dict[str, object]]:
    """Run every command and return the facts and pictures."""
    part = lab.repo / "part.ocad.d"
    lab.branch("tower", HUB)
    lab.branch("mounts", MOUNTS)
    lab.branch("rival", RIVAL)

    # 1. The same one-dimension edit, as source and as STEP.
    changes = json.loads(lab.musubicad("diff", str(lab.base), str(lab.variant("tower", HUB)), "--json",
                                         ok=False).stdout)  # like `diff`, exits 1 when documents differ
    require(len(changes["changes"]) == len(HUB), "the diff lists exactly the edited dimensions")
    step_diff = lab.git("diff", "--unified=0", "main", "tower", "--", "part.step").splitlines()
    step_added = [line[1:].strip() for line in step_diff if line.startswith("+") and not line.startswith("+++")]
    step_sample = next((line for line in step_added if "CARTESIAN_POINT" in line and line.endswith(";")), None)
    require(step_sample is not None, "the STEP diff changes raw coordinates")

    # 2. Merge both branches: Git merges STEP as text, MusubiCAD by meaning.
    lab.git("checkout", "-q", "tower")
    lab.git("merge", "mounts", ok=False)
    unmerged = lab.git("diff", "--name-only", "--diff-filter=U").split()
    require(unmerged == ["part.step"], f"only the STEP file conflicts, got {unmerged}")
    step_conflicts = len(re.findall(r"^<<<<<<<", (lab.repo / "part.step").read_text(), re.M))
    lab.musubicad("validate", "part.ocad.d")
    merged, merged_volume = lab.compare(part)
    lab.commit("merged")

    # 3. Two branches that want different values for one dimension.
    lab.git("merge", "rival", ok=False)
    conflicts = json.loads(lab.musubicad("conflicts", "part.ocad.d", ok=False).stdout)
    require(len(conflicts) == 1, f"one semantic conflict, got {conflicts}")
    lab.git("merge", "--abort")

    # 4. An edit the part cannot survive.
    before = tree_hash(part)
    refusal = lab.patch(part, BREAKING, ok=False)
    require("the document was not changed" in refusal and tree_hash(part) == before, "refused edit is byte-identical")
    require(lab.git("status", "--porcelain") == "", "git status is clean after the refusal")
    broken = re.search(r"feature '(feature:\w+)'.*one resulting Solid, got (\d+)", refusal)
    require(broken is not None, "the refusal names the feature")

    plain = lab.work / "plain.png"
    lab.musubicad("preview", "part.ocad.d", str(plain), "--width", "1200", "--height", "900")

    # Pictures: the tower growing, each step a verified patch.
    steps = {f"grow{h}": {"upper_hub_height": f"{h} mm", "upper_hub_diameter": f"{w} mm"}
             for h, w in GROWTH_MM[1:-1]}
    steps |= {"mounts": MOUNTS, "rival": RIVAL}
    with ThreadPoolExecutor(max_workers=4) as pool:
        drawn = dict(zip(steps, pool.map(lambda item: lab.compare(lab.variant(*item)), steps.items())))
    start, _ = lab.compare(lab.base)
    tower, tower_volume = lab.compare(lab.work / "tower.ocad.d")
    mounts, mounts_volume = drawn["mounts"]
    rival, rival_volume = drawn["rival"]
    for key in ("added", "removed"):
        both = tower_volume[key] + mounts_volume[key]
        require(abs(merged_volume[key] - both) < 0.5, f"the merge holds both branches' {key} material")

    # 5. The arm through its own joint limits, and the simulator export.
    gif = lab.work / "arm.gif"
    lab.musubicad("animate-joints", str(ARM), str(gif),
                  "--pose", "base_yaw=65deg,shoulder=20deg,elbow=-35deg,wrist_roll=40deg,wrist_pitch=-25deg,flange_roll=60deg",
                  "--pose", "base_yaw=-55deg,shoulder=-15deg,elbow=25deg,wrist_roll=-50deg,wrist_pitch=35deg,flange_roll=-60deg",
                  "--frames-per-move", "12", "--width", "1120", "--height", "744", "--style", "plain")
    # The clip keeps its joint-angle caption clear of the arm; leave that strip out.
    arm = [f.convert("RGB").crop((0, 0, f.width, f.height - ARM_CAPTION_PX)) for f in ImageSequence.Iterator(Image.open(gif))]
    export = lab.work / "urdf"
    export.mkdir()
    lab.musubicad("export", str(ARM), str(export / "arm.urdf"))
    urdf = (export / "arm.urdf").read_text()

    facts = {
        "example": ACTUATOR.relative_to(REPO).as_posix(),
        "diff": {"edit": HUB, "summary": changes.get("summary"), "volumes_mm3": tower_volume, "step_lines_changed": len(step_added), "step_sample": step_sample},
        "merge": {"branches": {"tower": HUB, "mounts": MOUNTS}, "volumes_mm3": merged_volume,
                  "source_conflicts": 0, "step_conflict_hunks": step_conflicts},
        "conflict": {"found": conflicts, "rival_volumes_mm3": rival_volume},
        "refusal": {"edit": BREAKING, "feature": broken.group(1), "solids": int(broken.group(2)), "message": refusal.strip()},
        "simulate": {"example": ARM.relative_to(REPO).as_posix(),
                     "revolute_joints": len(re.findall(r'<joint [^>]*type="revolute"', urdf)),
                     "links_with_mass": urdf.count("<mass "), "stl_files": len(list(export.glob("*.stl")))},
    }
    pictures = {"start": start, "tower": tower, "mounts": mounts, "rival": rival, "merged": merged,
                "plain": trim(Image.open(plain)), "arm": arm,
                "growth": [start, *(drawn[f"grow{h}"][0] for h, _ in GROWTH_MM[1:-1]), tower]}
    return facts, pictures


class Film:
    def __init__(self) -> None:
        self.frames: list[Image.Image] = []
        self.durations: list[int] = []

    def add(self, frame: Image.Image, ms: int) -> None:
        self.frames.append(frame)
        self.durations.append(ms)


def centred(d: ImageDraw.ImageDraw, x: float, y: float, text: str, face: ImageFont.FreeTypeFont, fill) -> None:
    d.text((x - d.textlength(text, font=face) / 2, y), text, font=face, fill=fill)


def slide(scene: int, title: str, rows: list[tuple[str, str, tuple[int, int, int]]]) -> tuple[Image.Image, ImageDraw.ImageDraw]:
    """Title, empty stage, up to two evidence rows and the scene chips."""
    image = Image.new("RGB", SIZE, INK)
    d = ImageDraw.Draw(image)
    d.text((40, 30), str(scene + 1), font=font(52, True), fill=ACCENT)
    d.text((96, 37), title, font=font(40, True), fill=TEXT)
    y = 532
    for label, text, colour in rows:
        d.text((40, y), label, font=font(21, True), fill=colour)
        d.text((236, y), text, font=font(21), fill=TEXT)
        y += 38
    x = 40
    for index, name in enumerate(SCENES):
        active = index == scene
        d.rounded_rectangle((x, 634, x + 212, 641), radius=3, fill=ACCENT if active else (45, 55, 72))
        d.text((x, 646), name, font=font(14, active), fill=TEXT if active else DIM)
        x += 227
    return image, d


def panel(image: Image.Image, box: tuple[int, int, int, int], caption: str = "", outline=(52, 63, 82)) -> None:
    x, y, w, h = box
    d = ImageDraw.Draw(image)
    d.rounded_rectangle((x, y, x + w, y + h), radius=12, fill=PAPER, outline=outline, width=3)
    if caption:
        centred(d, x + w / 2, y + 12, caption, font(20, True), INK)


def stand(image: Image.Image, part: Image.Image, box: tuple[int, int, int, int], width: int) -> None:
    """Draw a part at a common scale: the base plate always spans `width`."""
    x, y, w, h = box
    part = part.resize((width, round(part.height * width / part.width)), Image.LANCZOS)
    image.paste(part, (x + (w - width) // 2, y + h - 14 - part.height))


def build(facts: dict, pictures: dict) -> Film:
    film = Film()
    sx, sy, sw, sh = STAGE
    diff, merge = facts["diff"], facts["merge"]

    # 1. Diff
    title = "See exactly what an edit changed"
    left, right = (sx, sy, 760, sh), (sx + 780, sy, 340, sh)
    for index, picture in enumerate(pictures["growth"]):
        text = "hub height 32 → {} mm,  diameter 52 → {} mm" if index else "hub height {} mm,  diameter {} mm"
        image, _ = slide(0, title, [("The edit", text.format(*GROWTH_MM[index]), ACCENT)])
        panel(image, left)
        stand(image, picture, left, 500)
        film.add(image, 900 if index == 0 else 90)
    for reveal in (1, 2):
        rows = [("As STEP in Git", f"{diff['step_lines_changed']:,} changed lines like  {diff['step_sample']}", BAD),
                ("MusubiCAD", "2 dimensions changed, and exactly the material they add", GOOD)][:reveal]
        image, d = slide(0, title, rows)
        panel(image, left)
        stand(image, pictures["tower"], left, 500)
        d = ImageDraw.Draw(image)
        for row, (name, colour, key) in enumerate([("added", (33, 158, 84), "added"), ("removed", (214, 52, 56), "removed"),
                                                   ("unchanged", (143, 153, 168), "unchanged")]):
            y = sy + 52 + row * 112
            d.rounded_rectangle((right[0], y, right[0] + 14, y + 76), radius=5, fill=colour)
            d.text((right[0] + 34, y), name, font=font(20), fill=DIM)
            d.text((right[0] + 34, y + 30), mm3(diff["volumes_mm3"][key]), font=font(30, True), fill=TEXT)
        film.add(image, 1100 if reveal == 1 else 2100)

    # 2. Merge
    title = "Merge two branches of the same part"
    boxes = [(sx + i * 380, sy, 360, sh) for i in range(3)]
    labels = ["branch: tower", "branch: mounts", "git merge"]
    for shown in (1, 2, 3, 4):
        rows = [("As STEP in Git", f"merge conflict in {merge['step_conflict_hunks']} places", BAD),
                ("MusubiCAD", "merged by meaning, then rebuilt: both edits, no conflict", GOOD)]
        image, _ = slide(1, title, rows[: max(0, shown - 2)])
        for index, key in enumerate(["tower", "mounts", "merged"][: min(shown, 3)]):
            done = index == 2
            panel(image, boxes[index], labels[index], GOOD if done else (52, 63, 82))
            stand(image, pictures[key], boxes[index], 326)
        d = ImageDraw.Draw(image)
        for index, sign in enumerate(["+", "→"][: max(0, min(shown, 3) - 1)]):
            cx, cy = boxes[index][0] + 370, sy + sh // 2
            d.ellipse((cx - 24, cy - 24, cx + 24, cy + 24), fill=ACCENT)
            centred(d, cx, cy - 21, sign, font(32, True), INK)
        film.add(image, [900, 1000, 1500, 2300][shown - 1])

    # 3. Conflict
    found = facts["conflict"]["found"][0]
    title = "A real conflict names the dimension"
    image, d = slide(2, title, [("Conflict", f"{found['id'].removeprefix('param:')}  ·  base {found['base']}", BAD),
                                ("MusubiCAD", "one question to answer, not broken geometry", GOOD)])
    for index, (key, label) in enumerate([("tower", f"ours: {found['ours']}"), ("rival", f"theirs: {found['theirs']}")]):
        box = (sx + index * 570, sy, 550, sh)
        panel(image, box, label, BAD)
        stand(image, pictures[key], box, 400)
    d = ImageDraw.Draw(image)
    cx, cy = sx + 560, sy + sh // 2
    d.ellipse((cx - 34, cy - 34, cx + 34, cy + 34), fill=BAD)
    centred(d, cx, cy - 24, "?", font(40, True), INK)
    film.add(image, 2900)

    # 4. Refuse
    refusal = facts["refusal"]
    title = "An edit that breaks the part is never saved"
    edit = ("The edit", f"shaft_diameter  24 mm → {refusal['edit']['shaft_diameter']}", ACCENT)
    for refused in (False, True):
        rows = [edit, ("MusubiCAD", f"refused: {refusal['feature']} would break into {refusal['solids']} solids · file unchanged, byte for byte", GOOD)]
        image, _ = slide(3, title, rows if refused else rows[:1])
        box = (sx, sy, sw, sh)
        panel(image, box, outline=BAD if refused else (52, 63, 82))
        stand(image, pictures["plain"], box, 470)
        if refused:
            d = ImageDraw.Draw(image)
            d.rounded_rectangle((820, 292, 1130, 364), radius=12, fill=(186, 40, 44))
            centred(d, 975, 306, "✗ REFUSED", font(34, True), (255, 255, 255))
        film.add(image, 2700 if refused else 1100)

    # 5. Simulate
    sim = facts["simulate"]
    rows = [("One command", "musubicad export six_axis_arm.ocad.d arm.urdf", ACCENT),
            ("MusubiCAD", f"{sim['revolute_joints']} limited joints, masses and inertia from the rebuilt solids", GOOD)]
    arm = pictures["arm"]
    boxes_union = [ImageChops.difference(f, Image.new("RGB", f.size, f.getpixel((0, 0)))).getbbox() for f in arm]
    crop = (min(b[0] for b in boxes_union), min(b[1] for b in boxes_union),
            max(b[2] for b in boxes_union), max(b[3] for b in boxes_union))
    scale = min((sw - 60) / (crop[2] - crop[0]), (sh - 28) / (crop[3] - crop[1]))
    size = (round((crop[2] - crop[0]) * scale), round((crop[3] - crop[1]) * scale))
    for frame in arm:
        image, _ = slide(4, "The same model drives the robot", rows)
        panel(image, (sx, sy, sw, sh))
        image.paste(frame.crop(crop).resize(size, Image.LANCZOS), (sx + (sw - size[0]) // 2, sy + (sh - size[1]) // 2))
        film.add(image, 90)

    # Recap: all five results at once.
    stills = [film.frames[i] for i in recap_indices(film, len(arm))]
    image = Image.new("RGB", SIZE, INK)
    d = ImageDraw.Draw(image)
    for index, still in enumerate(stills):
        x, y = 40 + (index % 3) * 380, 34 + (index // 3) * 220
        tile = still.crop((sx - 6, sy - 6, sx + sw + 6, sy + sh + 6)).resize((360, 122), Image.LANCZOS)
        d.rounded_rectangle((x, y, x + 360, y + 196), radius=12, fill=(28, 35, 48))
        image.paste(tile, (x, y + 14))
        centred(d, x + 180, y + 150, SCENES[index], font(24, True), TEXT)
    mark = Image.open(ASSETS / "musubicad-mark.png").convert("RGBA").resize((170, 170), Image.LANCZOS)
    image.paste(mark, (40 + 2 * 380 + 95, 34 + 220 + 13), mark)
    centred(d, 600, 494, "CAD you can diff, merge and trust", font(44, True), TEXT)
    centred(d, 600, 560, "for people and coding agents · open source", font(23), DIM)
    centred(d, 600, 606, "github.com/rsasaki0109/MusubiCAD", font(20, mono=True), ACCENT)
    film.add(image, 3400)
    return film


def recap_indices(film: Film, arm_frames: int) -> list[int]:
    """Last frame of each scene, with the arm at its first pose."""
    first_arm = len(film.frames) - arm_frames
    diff_end = len(GROWTH_MM) + 1
    return [diff_end, diff_end + 4, diff_end + 5, first_arm - 1, first_arm + arm_frames // 3]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--musubicad", default="musubicad")
    parser.add_argument("--output-dir", type=Path, default=OUTPUT)
    args = parser.parse_args()
    cli = shutil.which(args.musubicad)
    if not cli:
        parser.error(f"executable not found: {args.musubicad}")
    sources = {path: tree_hash(path) for path in (ACTUATOR, ARM)}
    with tempfile.TemporaryDirectory(prefix="musubicad-montage-") as work:
        facts, pictures = collect(Lab(str(Path(cli).resolve()), Path(work)))
        film = build(facts, pictures)
    require(all(tree_hash(path) == value for path, value in sources.items()), "examples are unchanged")

    args.output_dir.mkdir(parents=True, exist_ok=True)
    target = args.output_dir / "montage.gif"
    frames = [f.quantize(colors=256, method=Image.Quantize.MEDIANCUT, kmeans=2, dither=Image.Dither.NONE)
              for f in film.frames]
    frames[0].save(target, save_all=True, append_images=frames[1:], duration=film.durations, loop=0, optimize=True)
    size = target.stat().st_size
    require(size <= MAX_BYTES, f"{size} bytes is within {MAX_BYTES}")
    facts["gif"] = {"width_px": SIZE[0], "height_px": SIZE[1], "frames": len(frames),
                    "duration_ms": sum(film.durations), "bytes": size}
    (args.output_dir / "manifest.json").write_text(json.dumps(facts, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"{target}: {len(frames)} frames, {sum(film.durations) / 1000:.1f} s, {size / 1e6:.2f} MB")


if __name__ == "__main__":
    main()
