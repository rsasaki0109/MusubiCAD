// ADR-152 comparison with a version in Git. Disposable view state; Git, geometry and volumes stay backend-owned.
const createVersionControls = ({compare, context, setStatus}) => {
  const control = id => document.getElementById(`version-${id}`);
  const view = createComparisonView("version");
  let versions = [], sequence = 0;
  function clear() {
    sequence++; view.clear();
    control("result").hidden = true;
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
  function show(result, version) {
    control("title").textContent = `Since ${label(version)}`;
    view.show(result, result.changes, result.other_changes);
    control("result").hidden = false;
  }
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
