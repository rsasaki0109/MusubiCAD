"""Render docs/assets/hero-montage/montage.gif, the moving banner of the README.

Six fast shots and an end card. Every shape is a real regeneration made while
this script runs, and every number is read from command output:

1. one dimension grows and the solid follows;
2. five other parts rebuild the same way;
3. the material an edit adds (`musubicad preview --compare`);
4. two Git branches of one part merged with the `musubicad` merge driver;
5. a refused edit, with the source checked byte for byte;
6. the six-axis arm moving through its joints.

A result that no longer supports its caption stops the script.

    cargo build --release -p opencad-cli
    python docs/assets/generate-hero-montage.py --musubicad target/release/musubicad

Needs Git, Pillow and the Inter fonts (`apt install fonts-inter`). No GPU. No
checked-in example is written.
"""

from __future__ import annotations

import argparse
import colorsys
from concurrent.futures import ThreadPoolExecutor
import importlib.util
import json
from pathlib import Path
import re
import shutil
import tempfile

from PIL import Image, ImageChops, ImageDraw, ImageFont, ImageSequence

ASSETS = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("difference_montage", ASSETS / "generate-difference-montage.py")
story = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(story)
require, REPO = story.require, story.REPO

OUTPUT = ASSETS / "hero-montage"
MAX_BYTES = 6_000_000
W, H = 1200, 560
FRAME_MS = 80
STAGE = (520, 24, 660, 512)  # x, y, w, h of the shape; the words stay left of it
TOP, BOTTOM = (34, 40, 53), (12, 14, 19)
TEXT, DIM = (240, 244, 250), (150, 161, 180)
ACCENT, GOOD, BAD = (109, 213, 255), (94, 214, 141), (255, 104, 96)
STEPS = 12

RED_FLASH = [(120, 26, 32), (92, 24, 30), (66, 22, 28), (48, 20, 26), (48, 20, 26)]

# example, parameter, from, to, words shown with the value, hue (None keeps the renderer's blue)
SWEEPS = [
    ("robot_joint_actuator", "upper_hub_height", "24mm", "60mm", "hub height", None),
    ("bearing_carrier", "bore_diameter", "8mm", "26mm", "bore", 0.09),
    ("physical_rectangular_revolve", "turn_angle", "60deg", "330deg", "turn", 0.73),
    ("tapered_rib_plate", "rib_height", "8mm", "26mm", "rib", 0.50),
    ("ellipse_plate", "minor_radius", "8mm", "24mm", "minor radius", 0.92),
    ("cylindrical_draft", "draft_angle_rad", "2deg", "14deg", "draft", 0.13),
]
POSES = [
    "base_yaw=65deg,shoulder=20deg,elbow=-35deg,wrist_roll=40deg,wrist_pitch=-25deg,flange_roll=60deg",
    "base_yaw=-55deg,shoulder=-15deg,elbow=25deg,wrist_roll=-50deg,wrist_pitch=35deg,flange_roll=-60deg",
]


def font(size: int, weight: str = "ExtraBold") -> ImageFont.FreeTypeFont:
    return ImageFont.truetype(f"/usr/share/fonts/opentype/inter/InterDisplay-{weight}.otf", size)


def cutout(image: Image.Image, tolerance: int = 6) -> Image.Image:
    """The shape and its shadow, without the renderer's row-by-row background."""
    image = image.convert("RGB")
    rows = image.crop((0, 0, 1, image.height)).resize(image.size)
    r, g, b = ImageChops.difference(image, rows).split()
    mask = ImageChops.lighter(ImageChops.lighter(r, g), b).point(lambda v: 255 if v > tolerance else 0)
    image.putalpha(mask)
    return image


def solid_box(shape: Image.Image) -> tuple[int, int, int, int]:
    """Bounds of the lit solid, leaving out its darker shadow."""
    r, g, b, a = shape.split()
    lit = ImageChops.lighter(ImageChops.lighter(r, g), b).point(lambda v: 255 if v > 75 else 0)
    box = ImageChops.multiply(lit, a).getbbox()
    require(box is not None, "the renderer drew a shape")
    return box


def crop_together(frames: list[Image.Image]) -> list[Image.Image]:
    boxes = [solid_box(f) for f in frames]
    box = (min(b[0] for b in boxes) - 30, min(b[1] for b in boxes) - 10,
           max(b[2] for b in boxes) + 30, max(b[3] for b in boxes) + 40)
    return [f.crop(box) for f in frames]


def same_scale(shape: Image.Image, plate_px: int = 1000) -> Image.Image:
    """Undo per-picture framing: the base plate, the widest thing, sets the scale."""
    x0, _, x1, y1 = solid_box(shape)
    scale = plate_px / (x1 - x0)
    canvas = Image.new("RGBA", (plate_px + 60, 960))
    shape = shape.resize((round(shape.width * scale), round(shape.height * scale)), Image.LANCZOS)
    canvas.paste(shape, (30 - round(x0 * scale), 920 - round(y1 * scale)))
    return canvas


def tint(shape: Image.Image, hue: float | None) -> Image.Image:
    """Give a part its own colour in the film; shape and shading stay as rendered."""
    if hue is None:
        return shape
    full = [colorsys.hsv_to_rgb(hue, 0.78, v / 255) for v in range(256)]
    *rgb, alpha = shape.split()
    light = ImageChops.lighter(ImageChops.lighter(rgb[0], rgb[1]), rgb[2]).point(lambda v: min(255, round(v * 1.25)))
    shadow = light.point(lambda v: 255 if v < 60 else 0)
    painted = Image.merge("RGB", [light.point([round(c[i] * 255) for c in full]) for i in range(3)])
    painted.paste(shape.convert("RGB"), mask=shadow)
    painted.putalpha(alpha)
    return painted


def gif_frames(path: Path) -> list[Image.Image]:
    return [cutout(f, 12) for f in ImageSequence.Iterator(Image.open(path))]


def sweep(lab, item: tuple) -> tuple[list[Image.Image], list[str]]:
    example, parameter, start, end, _, hue = item
    target = lab.work / f"{example}.gif"
    document = REPO / "examples" / f"{example}.ocad.d"
    out = lab.musubicad("animate-sweep", str(document), str(target), "--param", parameter, "--from", start,
                        "--to", end, "--steps", str(STEPS), "--no-caption", "--style", "dark",
                        "--width", "900", "--height", "700").stdout
    values = [s["expr"] for s in json.loads(out)["samples"]]
    frames = gif_frames(target)
    require(len(values) == STEPS and len(frames) >= STEPS, f"{example} regenerated {STEPS} times")
    return [tint(f, hue) for f in crop_together(frames[:STEPS])], values


def picture(lab, document: Path, compare: bool = True) -> tuple[Image.Image, dict[str, float]]:
    png = lab.work / f"{document.parent.name}-{document.name}-{compare}.png"
    extra = ["--compare", str(lab.base)] if compare else []
    out = lab.musubicad("preview", str(document), str(png), "--style", "dark",
                        "--width", "1200", "--height", "900", *extra).stdout
    found = re.search(r"added ([\d.]+) mm³, removed ([\d.]+) mm³", out)
    require(not compare or found is not None, "preview --compare reports volumes")
    volumes = dict(zip(("added", "removed"), map(float, found.groups()))) if found else {}
    return same_scale(cutout(Image.open(png))), volumes


def collect(lab) -> tuple[dict, dict]:
    part = lab.repo / "part.ocad.d"
    lab.branch("tower", story.HUB)
    lab.branch("mounts", story.MOUNTS)

    lab.git("checkout", "-q", "tower")
    lab.git("merge", "mounts", ok=False)  # the STEP export beside the part conflicts, the part does not
    unmerged = lab.git("diff", "--name-only", "--diff-filter=U").split()
    require(unmerged == ["part.step"], f"the part merges without a conflict, got {unmerged}")
    lab.musubicad("validate", "part.ocad.d")
    lab.commit("merged")

    before = story.tree_hash(part)
    refusal = lab.patch(part, story.BREAKING, ok=False)
    require("the document was not changed" in refusal and story.tree_hash(part) == before, "refused edit is byte-identical")

    growth = [lab.variant(f"grow{h}", {"upper_hub_height": f"{h} mm", "upper_hub_diameter": f"{w} mm"})
              for h, w in story.GROWTH_MM[1:]]
    mounts = lab.variant("mounts", story.MOUNTS)
    arm_gif = lab.work / "arm.gif"
    with ThreadPoolExecutor(max_workers=4) as pool:
        arm_job = pool.submit(lab.musubicad, "animate-joints", str(story.ARM), str(arm_gif),
                              *(x for pose in POSES for x in ("--pose", pose)), "--frames-per-move", "11",
                              "--width", "1200", "--height", "900", "--style", "dark", "--no-caption")
        sweeps = [pool.submit(sweep, lab, item) for item in SWEEPS]
        grown = [pool.submit(picture, lab, document) for document in growth]
        rest = [pool.submit(picture, lab, mounts), pool.submit(picture, lab, part), pool.submit(picture, lab, part, False)]
        sweeps = [job.result() for job in sweeps]
        grown = [job.result() for job in grown]
        (mounts_shape, mounts_v), (merged, merged_v), (plain, _) = [job.result() for job in rest]
        arm_job.result()
    lab.musubicad("export", str(story.ARM), str(lab.work / "arm.urdf"))
    joints = len(re.findall(r'<joint [^>]*type="revolute"', (lab.work / "arm.urdf").read_text()))
    require(joints == 6, f"the URDF has six joints, got {joints}")
    for key in ("added", "removed"):
        require(abs(merged_v[key] - grown[-1][1][key] - mounts_v[key]) < 0.5, f"the merge holds both branches' {key} material")
    arm = crop_together(gif_frames(arm_gif))
    parts = crop_together([*(shape for shape, _ in grown), mounts_shape, merged, plain])
    facts = {
        "sweeps": [{"example": f"examples/{e}.ocad.d", "parameter": p, "values": v}
                   for (e, p, *_), (_, v) in zip(SWEEPS, sweeps)],
        "diff": {"edit": story.HUB, "volumes_mm3": grown[-1][1]},
        "merge": {"branches": {"tower": story.HUB, "mounts": story.MOUNTS}, "part_conflicts": 0, "volumes_mm3": merged_v},
        "refusal": {"edit": story.BREAKING, "message": refusal.strip()},
        "arm": story.ARM.relative_to(REPO).as_posix(),
    }
    return facts, {"sweeps": sweeps, "growth": parts[:len(grown)], "added": [v["added"] for _, v in grown],
                   "mounts": parts[-3], "merged": parts[-2], "plain": parts[-1], "arm": arm}


def backdrop() -> Image.Image:
    column = Image.new("RGB", (1, H))
    column.putdata([tuple(round(a + (b - a) * y / (H - 1)) for a, b in zip(TOP, BOTTOM)) for y in range(H)])
    return column.resize((W, H))


BACKDROP = backdrop()


def place(frame: Image.Image, shape: Image.Image, box=STAGE, zoom: float = 1.0, dx: int = 0, dy: int = 0) -> None:
    x, y, w, h = box
    scale = min(w / shape.width, h / shape.height) * zoom
    shape = shape.resize((round(shape.width * scale), round(shape.height * scale)), Image.LANCZOS)
    frame.paste(shape, (x + (w - shape.width) // 2 + dx, y + (h - shape.height) // 2 + dy), shape)


def words(frame: Image.Image, title: str, value: str = "", note: str = "", colour=ACCENT, title_colour=TEXT) -> None:
    d = ImageDraw.Draw(frame)
    y = 142
    for line in title.split("\n"):
        d.text((56, y), line, font=font(78), fill=title_colour)
        y += 84
    if value:
        d.text((58, y + 26), value, font=font(44, "Bold"), fill=colour)
    if note:
        d.text((60, y + 84), note, font=font(24, "SemiBold"), fill=DIM)


def punch(index: int) -> float:
    """A cut lands slightly large and settles."""
    return (1.12, 1.05, 1.02)[index] if index < 3 else 1.0


def build(facts: dict, shots: dict) -> tuple[list[list[Image.Image]], list[int]]:
    """The film as one list of frames per shot, and every frame's duration."""
    film: list[list[Image.Image]] = []
    times: list[int] = []

    def add(frame: Image.Image, ms: int = FRAME_MS) -> None:
        film[-1].append(frame)
        times.append(ms)

    # 1. One number, one solid.
    film.append([])
    hub, values = shots["sweeps"][0]
    for shape, value in zip(hub, values):
        frame = BACKDROP.copy()
        place(frame, shape)
        words(frame, "Change\na number.", value, SWEEPS[0][4])
        add(frame, FRAME_MS if shape is not hub[-1] else 420)

    # 2. Quick cuts.
    for (*_, label, _), (shapes, values) in list(zip(SWEEPS, shots["sweeps"]))[1:]:
        film.append([])
        picks = [0, 2, 4, 5, 6, 7, 9, 11]
        for index, pick in enumerate(picks):
            frame = BACKDROP.copy()
            place(frame, shapes[pick], zoom=punch(index))
            words(frame, "The solid\nfollows.", values[pick], label)
            add(frame, FRAME_MS if index < len(picks) - 1 else 200)

    # 3. The material an edit adds.
    film.append([])
    for index, (shape, added) in enumerate(zip(shots["growth"], shots["added"])):
        frame = BACKDROP.copy()
        place(frame, shape, zoom=punch(index))
        words(frame, "See what\nit changed.", f"+{added:,.0f} mm³", "material added", GOOD)
        add(frame, FRAME_MS if index < len(shots["growth"]) - 1 else 1000)

    # 4. Two branches fly together.
    film.append([])
    tower, mounts = shots["growth"][-1], shots["mounts"]
    left, right = (470, 60, 350, 440), (830, 60, 350, 440)
    for index in range(4):
        frame = BACKDROP.copy()
        slide = (260, 110, 25, 0)[index]
        place(frame, tower, left, dy=-slide)
        place(frame, mounts, right, dy=slide)
        words(frame, "Merge two\nbranches.")
        add(frame, FRAME_MS if index < 3 else 800)
    for step in (45, 120):
        frame = BACKDROP.copy()
        place(frame, tower, left, dx=step)
        place(frame, mounts, right, dx=-step)
        words(frame, "Merge two\nbranches.")
        add(frame)
    for index in range(4):
        frame = BACKDROP.copy()
        place(frame, shots["merged"], zoom=punch(index))
        words(frame, "Merge two\nbranches.", f"{facts['merge']['part_conflicts']} conflicts", "both edits, one solid", GOOD)
        add(frame, FRAME_MS if index < 3 else 1100)

    # 5. The refusal.
    film.append([])
    new = facts["refusal"]["edit"]["shaft_diameter"]
    frame = BACKDROP.copy()
    place(frame, shots["plain"])
    words(frame, "Try to\nbreak it.", f"shaft {new}", "in a 60 mm hub", BAD)
    add(frame, 800)
    for index, shake in enumerate((22, -16, 10, -5, 0)):
        frame = Image.new("RGB", (W, H), RED_FLASH[index])
        place(frame, shots["plain"], dx=shake)
        words(frame, "Not\nsaved.", "file unchanged", "byte for byte", TEXT, BAD)
        add(frame, FRAME_MS if index < 4 else 1100)

    # 6. The robot.
    film.append([])
    for index, shape in enumerate(shots["arm"]):
        frame = BACKDROP.copy()
        place(frame, shape, zoom=punch(index))
        words(frame, "Make it\nmove.", "export to URDF", "six joints, one model")
        add(frame)

    # End card over every clip at once.
    film.append([])
    tiles = [shapes for shapes, _ in shots["sweeps"]] + [shots["growth"], shots["arm"]]
    mark = Image.open(ASSETS / "musubicad-mark.png").convert("RGBA").resize((150, 150), Image.LANCZOS)
    for index in range(12):
        frame = BACKDROP.copy()
        for slot, shapes in enumerate(tiles):
            box = (slot % 4 * 300 + 15, slot // 4 * 280 + 15, 270, 250)
            place(frame, shapes[index % len(shapes)], box)
        frame = Image.blend(frame, Image.new("RGB", (W, H), BOTTOM), min(0.80, 0.2 * index))
        if index >= 3:
            d = ImageDraw.Draw(frame)
            frame.paste(mark, ((W - 150) // 2, 72), mark)
            for text, y, face, fill in (("MusubiCAD", 226, font(92), TEXT),
                                        ("CAD you can diff, merge and trust.", 346, font(38, "Bold"), ACCENT),
                                        ("Open source. Built for people and coding agents.", 410, font(24, "SemiBold"), DIM)):
                d.text(((W - d.textlength(text, font=face)) / 2, y), text, font=face, fill=fill)
        add(frame, FRAME_MS if index < 11 else 2600)
    return film, times


def save(film: list[list[Image.Image]], times: list[int], target: Path) -> None:
    """One palette per shot, always holding the exact background, so nothing flickers."""
    fixed = [c for _, c in BACKDROP.getcolors()] + [TEXT, DIM, ACCENT, GOOD, BAD]
    paletted = []
    for shot in film:
        exact = fixed + (sorted(set(RED_FLASH)) if shot[-1].getpixel((0, 0)) == RED_FLASH[-1] else [])
        room = 256 - len(exact)
        sample = shot[:: max(1, len(shot) // 6)]
        sheet = Image.new("RGB", (W, H * len(sample)))
        for index, frame in enumerate(sample):
            sheet.paste(frame, (0, index * H))
        colours = sheet.quantize(colors=room, method=Image.Quantize.MAXCOVERAGE, kmeans=1).getpalette()[: room * 3]
        palette = Image.new("P", (1, 1))
        palette.putpalette([v for c in exact for v in c] + colours)
        paletted += [f.quantize(palette=palette, dither=Image.Dither.NONE) for f in shot]
    paletted[0].save(target, save_all=True, append_images=paletted[1:], duration=times, loop=0, optimize=False)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--musubicad", default="musubicad")
    parser.add_argument("--output-dir", type=Path, default=OUTPUT)
    args = parser.parse_args()
    cli = shutil.which(args.musubicad)
    if not cli:
        parser.error(f"executable not found: {args.musubicad}")
    examples = [REPO / "examples" / f"{item[0]}.ocad.d" for item in SWEEPS] + [story.ARM]
    before = [story.tree_hash(path) for path in examples]
    with tempfile.TemporaryDirectory(prefix="musubicad-hero-montage-") as work:
        facts, shots = collect(story.Lab(str(Path(cli).resolve()), Path(work)))
    require([story.tree_hash(path) for path in examples] == before, "examples are unchanged")
    film, times = build(facts, shots)

    args.output_dir.mkdir(parents=True, exist_ok=True)
    target = args.output_dir / "montage.gif"
    save(film, times, target)
    size = target.stat().st_size
    require(size <= MAX_BYTES, f"{size} bytes is within {MAX_BYTES}")
    facts["gif"] = {"width_px": W, "height_px": H, "frames": len(times), "duration_ms": sum(times), "bytes": size}
    (args.output_dir / "manifest.json").write_text(json.dumps(facts, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"{target}: {len(times)} frames, {sum(times) / 1000:.1f} s, {size / 1e6:.2f} MB")


if __name__ == "__main__":
    main()
