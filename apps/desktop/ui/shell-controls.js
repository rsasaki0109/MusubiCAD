// ADR-120 shells. Disposable form state; source, faces and verification stay backend-owned.
const createShellControls = ({plan: planCreate, apply: applyCreate, context, clearOtherDrafts, acceptHistory, reload, setBusy, setStatus}) => {
  const control = id => document.getElementById(`shell-${id}`);
  let state = null, reviewed = null, sequence = 0, working = false;
  const label = face => face.length === 2 ? `${face.toUpperCase()} side` : `${face[0].toUpperCase()}${face.slice(1)}`;
  const mm = value => (value * 1000).toFixed(6);
  const size = values => values.map(mm).join(" × ");
  const boxes = () => Array.from(control("faces").querySelectorAll("input"));
  const open = () => boxes().filter(box => box.checked).map(box => box.value);
  function cancel() { sequence++; reviewed = null; control("preview").hidden = true; }
  function showBody() {
    const body = state?.body;
    control("info").textContent = body ? `Hollows ${body.target_name}, ${size(body.size_m)} mm. Choose the faces to leave open; the walls grow inward.${state.faces.length < 6 ? " With rounded corners only the top and bottom can be opened." : ""}`
      : "Needs a plain upright box, which may have rounded vertical corners. Make holes and other cuts after the shell.";
    control("review").disabled = !body || !open().length;
  }
  function render(next) {
    cancel();
    const old = state && next && state.document_id === next.document_id ? open() : ["top"];
    state = next; control("faces").replaceChildren();
    for (const {face} of state?.faces ?? []) {
      const row = document.createElement("label"), box = document.createElement("input");
      box.type = "checkbox"; box.value = face; box.checked = old.includes(face);
      row.append(box, ` ${label(face)}`); control("faces").append(row);
    }
    showBody();
  }
  function changed() { clearOtherDrafts(); cancel(); }
  control("faces").addEventListener("change", () => { changed(); showBody(); });
  for (const id of ["thickness", "name"]) control(id).addEventListener("input", changed);
  control("cancel").addEventListener("click", cancel);
  document.addEventListener("keydown", event => { if (event.key === "Escape") cancel(); });
  control("form").addEventListener("submit", async event => {
    event.preventDefault(); const current = context();
    if (working || current.busy || !current.path || !state?.body || !open().length || state.revision !== current.revision) return;
    const create = {document_id: state.document_id, revision: state.revision, open_faces: open(),
      thickness: control("thickness").value.trim(), name: control("name").value.trim()};
    clearOtherDrafts(); cancel(); const seq = sequence; working = true;
    setStatus("Verifying shell…");
    try {
      const plan = await planCreate({path: current.path, create});
      const now = context();
      if (seq !== sequence || now.path !== current.path || now.loadSequence !== current.loadSequence || now.revision !== create.revision || now.busy) return;
      reviewed = {path: current.path, create: plan.create};
      control("effect").textContent = `${plan.create.name}: walls ${mm(plan.thickness_m)} mm (${plan.create.thickness}), open: ${plan.create.open_faces.map(label).join(", ")}. The hollow is ${size(plan.cavity_size_m)} mm. Removes ${(plan.removed_volume_m3 * 1e9).toFixed(6)} mm³, leaving ${(plan.volume_m3 * 1e9).toFixed(6)} mm³. Outer size is unchanged. Geometry and required checks passed. Source changes only when Create is pressed.`;
      control("preview").hidden = false; setStatus("Shell verified. Review before creating.");
    } catch (error) { if (seq === sequence) { cancel(); setStatus(`Shell refused: ${error}`); } }
    finally { working = false; }
  });
  control("apply").addEventListener("click", async () => {
    const current = context(), draft = reviewed;
    if (working || current.busy || !draft) return;
    if (draft.path !== current.path || draft.create.revision !== current.revision) { cancel(); return; }
    working = true; setBusy(true);
    try {
      const result = await applyCreate({path: draft.path, create: draft.create, history: current.history});
      acceptHistory(result.history); await reload(draft.path, {keepParamHistory: true}); setStatus("Created verified shell.");
    } catch (error) { setStatus(`Shell refused: ${error}`); }
    finally { working = false; setBusy(false); cancel(); }
  });
  return {render, cancel, busy: () => working};
};
