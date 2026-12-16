"""Contract tests for the GitHub Pages playground builder (no CLI needed)."""
from pathlib import Path
import re
import struct
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import build_pages_site as site  # noqa: E402


def test_catalog_points_at_checked_in_sources() -> None:
    slugs = [m.slug for m in site.PARTS] + [a.slug for a in site.ASSEMBLIES]
    assert len(slugs) == len(set(slugs)), f"duplicate slugs: {slugs}"
    for slug in slugs:
        # part.js only accepts this pattern in ?model=
        assert re.fullmatch(r"[a-z0-9_-]+", slug), slug
    for entry in [*site.PARTS, *site.ASSEMBLIES]:
        document = site.ROOT / "examples" / f"{entry.document}.ocad.d"
        assert (document / "manifest.ocad.json").is_file(), document
        assert (site.ASSETS / entry.thumbnail).is_file(), entry.thumbnail
    for part in site.PARTS:
        assert part.unit in ("mm", "deg"), part.unit
        assert part.start != part.end, part.slug
    for name in ("index.html", "part.html", "part.js", "viewer.css"):
        assert (site.SITE_SOURCE / name).is_file(), name
    assert (site.ASSETS / "musubicad-mark.png").is_file()


def test_number_formatting_is_stable() -> None:
    assert site.number(24.0) == "24"
    assert site.number(0.5) == "0.5"
    assert site.number(2.0 / 3.0) == "0.6667"
    assert site.number(-0.00001) == "0"


def test_stl_summary_reports_millimetres() -> None:
    triangle = [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.010, 0.0, 0.0, 0.0, 0.0205, 0.003]
    data = b"\0" * 80 + struct.pack("<I", 1) + struct.pack("<12f", *triangle) + b"\0\0"
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "t.stl"
        path.write_bytes(data)
        size, triangles = site.stl_summary(path)
    assert triangles == 1
    assert size == ["10", "20.5", "3"], size


def main() -> None:
    test_catalog_points_at_checked_in_sources()
    test_number_formatting_is_stable()
    test_stl_summary_reports_millimetres()
    print("pages playground contract: ok")


if __name__ == "__main__":
    main()
