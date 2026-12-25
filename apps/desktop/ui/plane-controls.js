// ADR-124 offset planes. Disposable form state; source and verification stay backend-owned.
const createPlaneControls = ({plan: planCreate, apply: applyCreate, context, clearOtherDrafts, acceptHistory, reload, setBusy, setStatus}) => {
  const control = id => document.getElementById(`plane-${id}`);
  let state = null, reviewed = null, sequence = 0, working = false;
  const point = values => values.map(value => (value * 1000).toFixed(6)).join(", ");
  const direction = values => values.map(value => (Math.abs(value) < 5e-7 ? 0 : value).toFixed(3)).join(", ");
  function cancel() { sequence++; reviewed = null; control("preview").hidden = true; }
  function render(next) {
    cancel(); state = next;
    const old = control("base").value;
    const choices = [...(state?.planes ?? []).map(choice => [{plane: choice.plane}, choice.plane]),
      ...(state?.datum_planes ?? []).map(choice => [{datum_plane: choice.feature_id}, `Datum · ${choice.name}`])];
    control("base").replaceChildren(...choices.map(([base, text]) => {
      const option = document.createElement("option"); option.value = JSON.stringify(base); option.textContent = text; return option;
    }));
    if ([...control("base").options].some(option => option.value === old)) control("base").value = old;
    control("review").disabled = !choices.length;
  }
  function changed() { clearOtherDrafts(); cancel(); }
  control("base").addEventListener("change", changed);
  for (const id of ["offset", "name"]) control(id).addEventListener("input", changed);
  control("cancel").addEventListener("click", cancel);
  document.addEventListener("keydown", event => { if (event.key === "Escape") cancel(); });
  control("form").addEventListener("submit", async event => {
    event.preventDefault(); const current = context();
    if (working || current.busy || !current.path || !state || state.revision !== current.revision) return;
    const create = {document_id: state.document_id, revision: state.revision, ...JSON.parse(control("base").value),
      offset_expr: control("offset").value.trim(), name: control("name").value.trim()};
    clearOtherDrafts(); cancel(); const seq = sequence; working = true;
    setStatus("Verifying plane…");
    try {
      const plan = await planCreate({path: current.path, create});
      const now = context();
      if (seq !== sequence || now.path !== current.path || now.loadSequence !== current.loadSequence || now.revision !== create.revision || now.busy) return;
      reviewed = {path: current.path, create: plan.create};
      control("effect").textContent = `${plan.create.name}: origin ${point(plan.frame.origin_m)} mm, facing ${direction(plan.frame.normal)}. Offset ${(plan.offset_m * 1000).toFixed(6)} mm. Existing features remain unchanged. Source changes only when Create is pressed.`;
      control("preview").hidden = false; setStatus("Plane verified. Review before creating.");
    } catch (error) { if (seq === sequence) { cancel(); setStatus(`Plane refused: ${error}`); } }
    finally { working = false; }
  });
  control("apply").addEventListener("click", async () => {
    const current = context(), draft = reviewed;
    if (working || current.busy || !draft) return;
    if (draft.path !== current.path || draft.create.revision !== current.revision) { cancel(); return; }
    working = true; setBusy(true);
    try {
      const result = await applyCreate({path: draft.path, create: draft.create, history: current.history});
      acceptHistory(result.history); await reload(draft.path, {keepParamHistory: true}); setStatus("Created verified plane.");
    } catch (error) { setStatus(`Plane refused: ${error}`); }
    finally { working = false; setBusy(false); cancel(); }
  });
  return {render, cancel, busy: () => working};
};
