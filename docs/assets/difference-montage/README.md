# What MusubiCAD does differently

![Montage](montage.gif)

The generator runs every command shown, in a temporary Git repository, and
draws the real results. Numbers on screen are read from command output, and
[manifest.json](manifest.json) records them. If a result stops supporting its
caption, the generator fails instead of drawing it.

```bash
cargo build --release -p opencad-cli
python -m pip install Pillow
python docs/assets/generate-difference-montage.py --musubicad target/release/musubicad
```

It needs Git and the DejaVu fonts, but no GPU. No checked-in example is written.

| Scene | What runs |
|---|---|
| Diff | `musubicad preview after.ocad.d change.png --compare before.ocad.d` on each step of a taller, wider hub |
| Merge | `git merge` of two branches with the `musubicad` merge driver; both branches' added and removed volumes must add up in the result |
| Conflict | `git merge` of a branch that wants another hub height, then `musubicad conflicts` |
| Refuse | `musubicad patch` with a 100 mm shaft; the source must stay byte-identical and `git status` clean |
| Simulate | `musubicad animate-joints` and the URDF export of the six-axis arm |

## About the STEP comparison

Both branches also commit the part as a STEP file, exported by MusubiCAD, and
Git merges it as text. STEP stands in for "geometry in a file" because anyone
can reproduce it. It is an exchange format, not another CAD program's native
file, so the montage says nothing about how a particular product handles
changes.

The result depends on the edits. The two edits shown conflict in nine places.
With only the hub height changed, Git's text merge of the STEP files succeeds.
Line counts vary just as much: of six single-dimension edits tried on this
part, the smallest changed 17 STEP lines and the largest 3,287.
