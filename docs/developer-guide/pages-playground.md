# GitHub Pages playground

The browser playground at <https://rsasaki0109.github.io/MusubiCAD/> lets anyone
drag a parameter or joint slider and see the regenerated solid without
installing anything.

## How it works

Browsers cannot run OpenCASCADE, so the site is **pre-computed** by the native
CLI and served as static files:

| Page | Source |
|---|---|
| `index.html` | `site/index.html` + generated `catalog.json` |
| `part.html?model=<slug>` | `site/part.html`, `site/part.js`; one binary STL per slider stop |
| `<slug>.html` (assemblies) | `musubicad export <assembly> <slug>.html` (joint sliders) |

For a part, `tools/build_pages_site.py` copies the checked-in example into a
temporary directory, applies a `set_parameter` DesignPatch with
`musubicad patch` (dry-run, validation, and mass verification included), and
exports `musubicad export <doc> NN.stl`. Checked-in documents are never
written. Any failing step aborts the build.

The slider therefore only offers the pre-computed stops (13 per part); it does
not interpolate geometry. STL coordinates are metres; the page reports sizes in
millimetres.

## Build locally

```bash
cargo build -p opencad-cli
python tools/build_pages_site.py --musubicad target/debug/musubicad --output target/pages
python -m http.server -d target/pages 8000   # open http://localhost:8000/
```

## Adding a model

Add a `PartSweep` (or `Assembly`) entry to `tools/build_pages_site.py`, pointing
at an `examples/*.ocad.d` document, one of its parameter names, a range with an
explicit unit (`mm` or `deg`), and a thumbnail under `docs/assets/`.
`python tools/test_build_pages_site.py` checks the catalog in CI.

## Deployment

`.github/workflows/pages.yml` builds and deploys on every push to `main` (and
on manual dispatch). One-time setup: **Settings → Pages → Build and deployment
→ Source: GitHub Actions**.
