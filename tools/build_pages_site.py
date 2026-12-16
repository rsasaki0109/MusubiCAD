"""Build the static GitHub Pages playground from checked-in MusubiCAD examples.

Build the native CLI first, then run:

    cargo build -p opencad-cli
    python tools/build_pages_site.py --musubicad target/debug/musubicad --output target/pages

The output directory is a self-contained static site:

* ``index.html``: gallery of everything below.
* ``part.html?model=<slug>``: one slider per part.  Every slider stop is a
  binary STL that the native CLI regenerated with OpenCASCADE after applying a
  ``set_parameter`` DesignPatch to a scratch copy of the example, so the page
  shows real CAD results instead of a browser-side approximation.
* ``<slug>.html``: assemblies exported with ``musubicad export <doc> x.html``
  (joint sliders with the same forward kinematics as the URDF export).

Checked-in example documents are never written; every patch goes to a copy in
a temporary directory.  Any regeneration or verification failure aborts the
build so a broken example cannot be published.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
SITE_SOURCE = ROOT / "site"
ASSETS = ROOT / "docs" / "assets"
STEPS = 13
BACK_LINK_ANCHOR = '<div id="hint">'
BACK_LINK = (
    '<a href="./" style="position:fixed;left:16px;bottom:12px;font-size:12px;'
    'color:var(--accent);text-decoration:none">← All models</a>\n'
)


@dataclass(frozen=True)
class PartSweep:
    slug: str
    title: str
    description: str
    document: str
    parameter: str
    start: float
    end: float
    unit: str
    thumbnail: str


@dataclass(frozen=True)
class Assembly:
    slug: str
    title: str
    description: str
    document: str
    thumbnail: str


PARTS = [
    PartSweep("actuator-hub", "Parametric actuator", "Change a dimension, rebuild the solid",
              "robot_joint_actuator", "upper_hub_height", 24, 60, "mm", "hero-gallery/actuator-hub.gif"),
    PartSweep("bearing-bore", "Bearing carrier", "Resize a real bearing bore",
              "bearing_carrier", "bore_diameter", 8, 26, "mm", "hero-gallery/bearing-bore.gif"),
    PartSweep("revolve-angle", "Revolve a profile", "A profile becomes a revolved solid",
              "physical_rectangular_revolve", "turn_angle", 60, 330, "deg", "hero-gallery/revolve-angle.gif"),
    PartSweep("cylindrical-draft", "Draft a cylinder", "Draft about a neutral plane",
              "cylindrical_draft", "draft_angle", 2, 14, "deg", "hero-gallery/cylindrical-draft.gif"),
    PartSweep("tapered-rib", "Tapered rib", "Grow a tapered reinforcement rib",
              "tapered_rib_plate", "rib_height", 8, 26, "mm", "hero-gallery/tapered-rib.gif"),
    PartSweep("ellipse-profile", "Ellipse profile", "An analytic ellipse drives the solid",
              "ellipse_plate", "minor_radius", 8, 24, "mm", "hero-gallery/ellipse-profile.gif"),
    PartSweep("variable-fillet", "Variable fillet", "Vary the radius along an edge",
              "variable_fillet_plate", "start_radius", 0.5, 2.5, "mm", "hero-gallery/variable-fillet.gif"),
]

ASSEMBLIES = [
    Assembly("six-axis-arm", "Six-axis robot arm", "Six joints from one Design Graph",
             "six_axis_arm", "hero-gallery/six-axis-arm.gif"),
    Assembly("robot-arm", "Robot arm assembly", "Mated parts with joint limits",
             "robot_arm_assembly", "robot-arm-orbit.gif"),
]


def run(musubicad: Path, *args: str | Path) -> str:
    result = subprocess.run(
        [str(musubicad), *map(str, args)], cwd=ROOT, capture_output=True, text=True,
    )
    if result.returncode != 0:
        raise SystemExit(
            f"musubicad {' '.join(map(str, args))} failed:\n{result.stdout}{result.stderr}"
        )
    return result.stdout


def number(value: float) -> str:
    text = f"{value:.4f}".rstrip("0").rstrip(".")
    return "0" if text == "-0" else text


def stl_summary(path: Path) -> tuple[list[str], int]:
    """Bounding-box size in millimetres (STL coordinates are metres) and triangle count."""
    data = path.read_bytes()
    (count,) = struct.unpack_from("<I", data, 80)
    lo = [float("inf")] * 3
    hi = [float("-inf")] * 3
    for t in range(count):
        values = struct.unpack_from("<9f", data, 84 + t * 50 + 12)
        for k in range(3):
            for a in range(3):
                v = values[k * 3 + a]
                lo[a] = min(lo[a], v)
                hi[a] = max(hi[a], v)
    return [f"{(hi[a] - lo[a]) * 1000.0:.1f}".removesuffix(".0") for a in range(3)], count


def parameter_id(musubicad: Path, document: Path, name: str) -> tuple[str, float | None]:
    rows = json.loads(run(musubicad, "params", document, "--json"))
    for row in rows:
        if row["id"] == f"param:{name}" or row.get("name") == name:
            current = row.get("value_mm")
            if current is None:
                current = row.get("value_deg")
            return row["id"], current
    names = ", ".join(row["id"] for row in rows)
    raise SystemExit(f"{document}: no parameter '{name}' (have {names})")


def build_part(musubicad: Path, part: PartSweep, output: Path, scratch: Path) -> dict:
    source = ROOT / "examples" / f"{part.document}.ocad.d"
    pid, current = parameter_id(musubicad, source, part.parameter)
    folder = output / "models" / part.slug
    folder.mkdir(parents=True)
    frames = []
    for index in range(STEPS):
        value = part.start + (part.end - part.start) * index / (STEPS - 1)
        expr = f"{number(value)} {part.unit}"
        work = scratch / f"{part.slug}-{index}"
        document = work / source.name
        shutil.copytree(source, document)
        patch = work / "patch.json"
        patch.write_text(json.dumps({
            "intent": f"Playground: set {part.parameter} to {expr}",
            "operations": [{"type": "set_parameter", "id": pid, "expr": expr}],
        }))
        run(musubicad, "patch", document, patch)
        file = f"{index:02d}.stl"
        run(musubicad, "export", document, folder / file)
        size, triangles = stl_summary(folder / file)
        frames.append({"value": value, "expr": expr, "file": file,
                       "size_mm": size, "triangles": triangles})
        print(f"  {part.slug}: {part.parameter} = {expr} ({triangles} triangles)")
    initial = 0
    if current is not None:
        initial = min(range(STEPS), key=lambda i: abs(frames[i]["value"] - current))
    model = {
        "slug": part.slug, "title": part.title, "description": part.description,
        "document": f"examples/{source.name}", "parameter": part.parameter,
        "unit": part.unit, "initial": initial, "frames": frames,
    }
    (folder / "model.json").write_text(json.dumps(model, indent=2) + "\n")
    return {"href": f"part.html?model={part.slug}", "title": part.title,
            "description": part.description, "thumbnail": part.thumbnail,
            "kind": f"Slider: {part.parameter} {number(part.start)}–{number(part.end)} {part.unit}"}


def build_assembly(musubicad: Path, assembly: Assembly, output: Path) -> dict:
    source = ROOT / "examples" / f"{assembly.document}.ocad.d"
    page = output / f"{assembly.slug}.html"
    run(musubicad, "export", source, page)
    html = page.read_text()
    if BACK_LINK_ANCHOR not in html:
        raise SystemExit(f"{page}: exported viewer has no {BACK_LINK_ANCHOR!r} to add a back link")
    page.write_text(html.replace(BACK_LINK_ANCHOR, BACK_LINK + BACK_LINK_ANCHOR, 1))
    print(f"  {assembly.slug}: exported web viewer")
    return {"href": f"{assembly.slug}.html", "title": assembly.title,
            "description": assembly.description, "thumbnail": assembly.thumbnail,
            "kind": "Joint sliders"}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--musubicad", type=Path, default=ROOT / "target/debug/musubicad")
    parser.add_argument("--output", type=Path, default=ROOT / "target/pages")
    args = parser.parse_args()
    musubicad = args.musubicad.resolve()
    output = args.output.resolve()

    if output.exists():
        shutil.rmtree(output)
    shutil.copytree(SITE_SOURCE, output)
    (output / "thumbs").mkdir()
    (output / ".nojekyll").write_text("")
    shutil.copy2(ASSETS / "musubicad-mark.png", output / "musubicad-mark.png")

    cards = []
    with tempfile.TemporaryDirectory(prefix="musubicad-pages-") as scratch:
        for assembly in ASSEMBLIES:
            cards.append(build_assembly(musubicad, assembly, output))
        for part in PARTS:
            cards.append(build_part(musubicad, part, output, Path(scratch)))
    for card in cards:
        name = Path(card["thumbnail"]).name
        shutil.copy2(ASSETS / card["thumbnail"], output / "thumbs" / name)
        card["thumbnail"] = f"thumbs/{name}"
    version = " · ".join(run(musubicad, "version").split("\n")).strip(" ·")
    (output / "catalog.json").write_text(
        json.dumps({"generator": version, "models": cards}, indent=2) + "\n"
    )
    print(f"site: {output} ({len(cards)} models)")


if __name__ == "__main__":
    main()
