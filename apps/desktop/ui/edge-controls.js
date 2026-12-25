// ADR-117/ADR-118 fillets and chamfers. Disposable form state; source, choices and verification stay backend-owned.
const createEdgeControls = ({kind, size, plan: planCreate, apply: applyCreate, context, clearOtherDrafts, acceptHistory, reload, setBusy, setStatus}) => {
  const control = id => document.getElementById(`${kind}-${id}`), title = kind[0].toUpperCase() + kind.slice(1);
  let state = null, reviewed = null, sequence = 0, working = false;
  const key = s => s.type === "top_edge" ? `edge:${s.side}` : s.type === "vertical_edge" ? `corner:${s.corner}` : `face:${s.face}`;
  const label = s => s.type === "top_edge" ? `Top edge, ${s.side.toUpperCase()} side`
    : s.type === "vertical_edge" ? `Vertical edge, ${s.corner.slice(0, 2).toUpperCase()} ${s.corner.slice(2).toUpperCase()} corner`
    : `All edges of the ${s.face.length === 2 ? `${s.face.toUpperCase()} side` : s.face} face`;
  const choice = () => state?.choices.find(c => key(c.selection) === control("edges").value);
  const mm = value => (value * 1000).toFixed(6);
  const point = values => values.map(mm).join(", ");
  function cancel() { sequence++; reviewed = null; control("preview").hidden = true; }
  function showEdges() {
    const c = choice();
    control("info").textContent = c ? `${c.selection.type === "face_perimeter" ? "Total length" : "Length"} ${mm(c.length_m)} mm, centre (${point(c.center_m)}) mm, on ${c.target_name}. The ${size} must be below ${mm(c[`${size}_limit_m`])} mm.`
      : "Needs a body with a straight, sharp edge at its very top or at an outer corner, or a plain rectangular outer face. Edges that touch an earlier fillet or chamfer are not offered.";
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
  for (const id of [size, "name"]) control(id).addEventListener("input", changed);
  control("cancel").addEventListener("click", cancel);
  document.addEventListener("keydown", event => { if (event.key === "Escape") cancel(); });
  control("form").addEventListener("submit", async event => {
    event.preventDefault(); const current = context(), c = choice();
    if (working || current.busy || !current.path || !c || state.revision !== current.revision) return;
    const create = {document_id: state.document_id, revision: state.revision, selection: c.selection,
      [size]: control(size).value.trim(), name: control("name").value.trim()};
    clearOtherDrafts(); cancel(); const seq = sequence; working = true;
    setStatus(`Verifying ${kind}…`);
    try {
      const plan = await planCreate({path: current.path, create});
      const now = context();
      if (seq !== sequence || now.path !== current.path || now.loadSequence !== current.loadSequence || now.revision !== create.revision || now.busy) return;
      reviewed = {path: current.path, create: plan.create};
      control("effect").textContent = `${plan.create.name}: ${label(plan.choice.selection)}, ${size} ${mm(plan[`${size}_m`])} mm (${plan.create[size]}). Removes ${(plan.removed_volume_m3 * 1e9).toFixed(6)} mm³, leaving ${(plan.volume_m3 * 1e9).toFixed(6)} mm³. Outer size is unchanged. Geometry and required checks passed. Source changes only when Create is pressed.`;
      control("preview").hidden = false; setStatus(`${title} verified. Review before creating.`);
    } catch (error) { if (seq === sequence) { cancel(); setStatus(`${title} refused: ${error}`); } }
    finally { working = false; }
  });
  control("apply").addEventListener("click", async () => {
    const current = context(), draft = reviewed;
    if (working || current.busy || !draft) return;
    if (draft.path !== current.path || draft.create.revision !== current.revision) { cancel(); return; }
    working = true; setBusy(true);
    try {
      const result = await applyCreate({path: draft.path, create: draft.create, history: current.history});
      acceptHistory(result.history); await reload(draft.path, {keepParamHistory: true}); setStatus(`Created verified ${kind}.`);
    } catch (error) { setStatus(`${title} refused: ${error}`); }
    finally { working = false; setBusy(false); cancel(); }
  });
  return {render, cancel, busy: () => working};
};
