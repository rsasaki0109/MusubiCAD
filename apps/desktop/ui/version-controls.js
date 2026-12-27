// ADR-152 comparison with a version in Git. Disposable view state; Git, geometry and volumes stay backend-owned.
const createVersionControls = ({compare, context, setStatus}) => {
  const control = id => document.getElementById(`version-${id}`);
  const VIEWS = {iso: "Isometric", front: "Front", top: "Top", right: "Right"};
  let versions = [], shown = null, view = "iso", sequence = 0;
  const volume = value => `${value.toFixed(3)} mm³`;
  function clear() {
    sequence++; shown = null;
    control("result").hidden = true;
    control("picture").removeAttribute("src");
  }
  function label(version) {
    return `${version.committed_at.slice(0, 16).replace("T", " ")}  ${version.short}  ${version.subject}`;
  }
  function render(state) {
    const old = control("select").value;
    clear();
    versions = state?.versions ?? [];
    control("select").replaceChildren(...versions.map(version => {
      const option = document.createElement("option");
      option.value = version.revision; option.textContent = label(version);
      return option;
    }));
    if (versions.some(version => version.revision === old)) control("select").value = old;
    control("info").textContent = versions.length
      ? "Shows what changed in this part since a version saved in Git. Nothing is written."
      : state?.unavailable ?? "Versions are not available.";
    control("compare-btn").disabled = control("select").disabled = !versions.length;
  }
  function draw() {
    const picture = shown.views.find(item => item.view === view) ?? shown.views[0];
    const only = control("only").checked && picture.changes_png_base64;
    control("picture").src = `data:image/png;base64,${only ? picture.changes_png_base64 : picture.png_base64}`;
    control("picture").alt = `${VIEWS[picture.view]} view: added ${volume(shown.added_mm3)}, removed ${volume(shown.removed_mm3)}`;
    for (const button of control("views").querySelectorAll("button")) {
      button.setAttribute("aria-pressed", String(button.dataset.view === picture.view));
    }
  }
  function show(result, version) {
    shown = result;
    control("title").textContent = `Since ${label(version)}`;
    control("added").textContent = `Added ${volume(result.added_mm3)}`;
    control("removed").textContent = `Removed ${volume(result.removed_mm3)}`;
    control("unchanged").textContent = `Unchanged ${volume(result.unchanged_mm3)}`;
    const same = !result.views.some(item => item.changes_png_base64);
    control("only").disabled = same;
    if (same) control("only").checked = false;
    const lines = [...result.changes];
    if (result.other_changes) lines.push(`${lines.length ? "And " : ""}${result.other_changes} other ${result.other_changes === 1 ? "difference" : "differences"} in the design`);
    if (same) lines.unshift("The shape is the same.");
    control("changes").replaceChildren(...lines.map(text => {
      const item = document.createElement("li");
      item.textContent = text;
      return item;
    }));
    control("result").hidden = false;
    draw();
  }
  for (const [name, text] of Object.entries(VIEWS)) {
    const button = document.createElement("button");
    button.type = "button"; button.dataset.view = name; button.textContent = text;
    button.addEventListener("click", () => { view = name; if (shown) draw(); });
    control("views").append(button);
  }
  control("only").addEventListener("change", () => { if (shown) draw(); });
  control("select").addEventListener("change", clear);
  control("close").addEventListener("click", clear);
  control("form").addEventListener("submit", async event => {
    event.preventDefault();
    const current = context(), version = versions.find(item => item.revision === control("select").value);
    if (current.busy || !current.path || !version) return;
    clear(); const seq = sequence;
    setStatus("Comparing with the saved version…");
    try {
      const result = await compare({path: current.path, revision: version.revision});
      const now = context();
      if (seq !== sequence || now.path !== current.path || now.loadSequence !== current.loadSequence) return;
      show(result, version); setStatus(`Compared with ${version.short}.`);
    } catch (error) { if (seq === sequence) setStatus(`Comparison refused: ${error}`); }
  });
  render(null);
  return {render};
};
