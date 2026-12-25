// ADR-117. Disposable form state; source, choices and verification stay backend-owned.
const createFilletControls = ({invoke, context, clearOtherDrafts, acceptHistory, reload, setBusy, setStatus}) => {
  const control = id => document.getElementById("fillet-" + id);
  let state = null, reviewed = null, sequence = 0, working = false;
  const key = s => s.type === "top_edge" ? `edge:${s.side}` : `face:${s.face}`;
  const label = s => s.type === "top_edge" ? `Top edge, ${s.side.toUpperCase()} side`
    : `All edges of the ${s.face.length === 2 ? `${s.face.toUpperCase()} side` : s.face} face`;
  const choice = () => state?.choices.find(c => key(c.selection) === control("edges").value);
  const mm = value => (value * 1000).toFixed(6);
  const point = values => values.map(mm).join(", ");
  function cancel() { sequence++; reviewed = null; control("preview").hidden = true; }
  function showEdges() {
    const c = choice();
    control("info").textContent = c ? `${c.selection.type === "top_edge" ? "Length" : "Total length"} ${mm(c.length_m)} mm, centre (${point(c.center_m)}) mm, on ${c.target_name}. The radius must be below ${mm(c.radius_limit_m)} mm.`
      : "Needs a body with a straight, sharp edge at its very top, or a plain rectangular outer face. Edges that touch an earlier fillet are not offered.";
    control("review").disabled = !c;
  }
  function render(next) {
    cancel(); state = next;
    const select = control("edges"), old = select.value; select.replaceChildren();
    for (const c of state?.choices ?? []) {
      const option = document.createElement("option"); option.value = key(c.selection); option.textContent = label(c.selection); select.append(option);
      if (option.value === old) select.value = old;
    }
    showEdges();
  }
  function changed() { clearOtherDrafts(); cancel(); }
  control("edges").addEventListener("change", () => { changed(); showEdges(); });
  for (const id of ["radius", "name"]) control(id).addEventListener("input", changed);
  control("cancel").addEventListener("click", cancel);
  document.addEventListener("keydown", event => { if (event.key === "Escape") cancel(); });
  control("form").addEventListener("submit", async event => {
    event.preventDefault(); const current = context(), c = choice();
    if (working || current.busy || !current.path || !c || state.revision !== current.revision) return;
    const create = {document_id: state.document_id, revision: state.revision, selection: c.selection,
      radius: control("radius").value.trim(), name: control("name").value.trim()};
    clearOtherDrafts(); cancel(); const seq = sequence; working = true;
    setStatus("Verifying fillet…");
    try {
      const plan = await invoke("plan_fillet_create_cmd", {path: current.path, create});
      const now = context();
      if (seq !== sequence || now.path !== current.path || now.loadSequence !== current.loadSequence || now.revision !== create.revision || now.busy) return;
      reviewed = {path: current.path, create: plan.create};
      control("effect").textContent = `${plan.create.name}: ${label(plan.choice.selection)}, radius ${mm(plan.radius_m)} mm (${plan.create.radius}). Removes ${(plan.removed_volume_m3 * 1e9).toFixed(6)} mm³, leaving ${(plan.volume_m3 * 1e9).toFixed(6)} mm³. Outer size is unchanged. Geometry and required checks passed. Source changes only when Create is pressed.`;
      control("preview").hidden = false; setStatus("Fillet verified. Review before creating.");
    } catch (error) { if (seq === sequence) { cancel(); setStatus(`Fillet refused: ${error}`); } }
    finally { working = false; }
  });
  control("apply").addEventListener("click", async () => {
    const current = context(), draft = reviewed;
    if (working || current.busy || !draft) return;
    if (draft.path !== current.path || draft.create.revision !== current.revision) { cancel(); return; }
    working = true; setBusy(true);
    try {
      const result = await invoke("apply_fillet_create_cmd", {path: draft.path, create: draft.create, history: current.history});
      acceptHistory(result.history); await reload(draft.path, {keepParamHistory: true}); setStatus("Created verified fillet.");
    } catch (error) { setStatus(`Fillet refused: ${error}`); }
    finally { working = false; setBusy(false); cancel(); }
  });
  return {render, cancel, busy: () => working};
};
