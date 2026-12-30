# The README banner

![Montage](montage.gif)

Every shape is a real regeneration and every number is read from command
output; [manifest.json](manifest.json) records them. If a result stops
supporting its caption, the generator fails instead of drawing it.

```bash
cargo build --release -p opencad-cli
sudo apt install fonts-inter
python -m pip install Pillow
python docs/assets/generate-hero-montage.py --musubicad target/release/musubicad
```

It needs Git but no GPU, and writes no checked-in example.

| Shot | What runs |
|---|---|
| Change a number / The solid follows | `musubicad animate-sweep` on six example parts |
| See what it changed | `musubicad preview --compare` on each step of a taller, wider hub |
| Merge two branches | `git merge` with the `musubicad` merge driver; the merged part must hold both branches' material |
| Try to break it / Not saved | `musubicad patch` with a 100 mm shaft; the source must stay byte-identical |
| Make it move | `musubicad animate-joints` on the six-axis arm, and its URDF export, which must hold six joints |

The editing is ours: the script places the shapes on one background, gives five
parts their own colour, and adds the cuts, the red flash and the words. "0
conflicts" is about the MusubiCAD part. A STEP export committed beside it does
conflict; [the longer montage](../difference-montage/README.md) shows that
comparison.
