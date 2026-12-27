// Pictures and words of a comparison (ADR-152, ADR-154). Holds only the chosen view.
const createComparisonView = prefix => {
  const control = id => document.getElementById(`${prefix}-${id}`);
  const VIEWS = {iso: "Isometric", front: "Front", top: "Top", right: "Right"};
  let shown = null, view = "iso";
  const volume = value => `${value.toFixed(3)} mm³`;
  function clear() { shown = null; control("picture").removeAttribute("src"); }
  function draw() {
    const picture = shown.views.find(item => item.view === view) ?? shown.views[0];
    const only = control("only").checked && picture.changes_png_base64;
    control("picture").src = `data:image/png;base64,${only ? picture.changes_png_base64 : picture.png_base64}`;
    control("picture").alt = `${VIEWS[picture.view]} view: added ${volume(shown.added_mm3)}, removed ${volume(shown.removed_mm3)}`;
    for (const button of control("views").querySelectorAll("button")) {
      button.setAttribute("aria-pressed", String(button.dataset.view === picture.view));
    }
  }
  // shape: volumes and views, or null when there is nothing to compare.
  function show(shape, changes, otherChanges) {
    clear(); shown = shape;
    control("shape").hidden = !shape;
    const same = shape && !shape.views.some(item => item.changes_png_base64);
    const lines = [...changes];
    if (otherChanges) lines.push(`${lines.length ? "And " : ""}${otherChanges} other ${otherChanges === 1 ? "difference" : "differences"} in the design`);
    if (same) lines.unshift("The shape is the same.");
    control("changes").replaceChildren(...lines.map(text => {
      const item = document.createElement("li");
      item.textContent = text;
      return item;
    }));
    if (!shape) return;
    control("added").textContent = `Added ${volume(shape.added_mm3)}`;
    control("removed").textContent = `Removed ${volume(shape.removed_mm3)}`;
    control("unchanged").textContent = `Unchanged ${volume(shape.unchanged_mm3)}`;
    control("only").disabled = same;
    if (same) control("only").checked = false;
    draw();
  }
  for (const [name, text] of Object.entries(VIEWS)) {
    const button = document.createElement("button");
    button.type = "button"; button.dataset.view = name; button.textContent = text;
    button.addEventListener("click", () => { view = name; if (shown) draw(); });
    control("views").append(button);
  }
  control("only").addEventListener("change", () => { if (shown) draw(); });
  return {show, clear};
};
