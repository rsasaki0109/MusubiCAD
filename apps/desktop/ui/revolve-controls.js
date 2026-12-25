// ADR-116. Disposable form state; source, choices and verification stay backend-owned.
const createRevolveControls = ({invoke, context, clearOtherDrafts, acceptHistory, reload, setBusy, setStatus}) => {
  const control = id => document.getElementById("revolve-" + id);
  let state = null, reviewed = null, sequence = 0, working = false;
  const profileKey = c => JSON.stringify([c.sketch_feature, c.profile_ref]);
  const axisKey = c => c.axis.type === "datum" ? c.axis.feature_id : (c.axis.reversed ? "-" : "+") + c.axis.axis;
  const choices = () => (state?.choices ?? []).filter(c => profileKey(c) === control("profile").value);
  const choice = () => choices().find(c => axisKey(c) === control("axis").value);
  const mm = value => (value * 1000).toFixed(6);
  const point = values => values.map(mm).join(", ");
  const direction = values => values.map(v => v.toFixed(6)).join(", ");
  function cancel() { sequence++; reviewed = null; control("preview").hidden = true; }
  function fill(id, items) {
    const select = control(id), old = select.value; select.replaceChildren();
    const seen = new Set();
    for (const [value, label] of items) {
      if (seen.has(value)) continue; seen.add(value);
      const option = document.createElement("option"); option.value = value; option.textContent = label; select.append(option);
    }
    if (seen.has(old)) select.value = old;
  }
  function showAxis() {
    const c = choice();
    control("info").textContent = c ? `Inner radius ${mm(c.inner_radius_m)} mm, outer radius ${mm(c.outer_radius_m)} mm, height ${mm(c.height_m)} mm. Axis through (${point(c.axis_origin_m)}) mm, direction (${direction(c.axis_direction)}); a partial turn is right-handed about it.`
      : "Draw a rectangle on a global plane, beside a global axis or a datum axis and parallel to it. Unavailable when the rectangle touches or crosses the axis, or when the part already has a body.";
    control("review").disabled = !c;
  }
  function showAxes() { fill("axis", choices().map(c => [axisKey(c), c.axis_name])); showAxis(); }
  function render(next) {
    cancel(); state = next;
    fill("profile", (state?.choices ?? []).map(c => [profileKey(c), `${c.sketch_name} · ${c.profile_ref}`])); showAxes();
  }
  function changed() { clearOtherDrafts(); cancel(); }
  control("profile").addEventListener("change", () => { changed(); showAxes(); });
  control("axis").addEventListener("change", () => { changed(); showAxis(); });
  for (const id of ["angle", "name"]) control(id).addEventListener("input", changed);
  control("cancel").addEventListener("click", cancel);
  document.addEventListener("keydown", event => { if (event.key === "Escape") cancel(); });
  control("form").addEventListener("submit", async event => {
    event.preventDefault(); const current = context(), c = choice();
    if (working || current.busy || !current.path || !c || state.revision !== current.revision) return;
    const create = {document_id: state.document_id, revision: state.revision, sketch_feature: c.sketch_feature, profile_ref: c.profile_ref,
      axis: c.axis, angle: control("angle").value.trim(), name: control("name").value.trim()};
    clearOtherDrafts(); cancel(); const seq = sequence; working = true;
    setStatus("Verifying revolve…");
    try {
      const plan = await invoke("plan_revolve_create_cmd", {path: current.path, create});
      const now = context();
      if (seq !== sequence || now.path !== current.path || now.loadSequence !== current.loadSequence || now.revision !== create.revision || now.busy) return;
      reviewed = {path: current.path, create: plan.create};
      const c = plan.choice, degrees = (plan.angle_rad * 180 / Math.PI).toFixed(6);
      control("effect").textContent = `${plan.create.name}: ${plan.full_turn ? "full turn" : `${degrees} deg`} about ${c.axis_name} (${plan.create.angle}). Inner radius ${mm(c.inner_radius_m)} mm, outer radius ${mm(c.outer_radius_m)} mm, height ${mm(c.height_m)} mm. Volume ${(plan.volume_m3 * 1e9).toFixed(6)} mm³. Bounds (${point(plan.bounds_m.min)}) to (${point(plan.bounds_m.max)}) mm. Geometry and required checks passed. The sketch and axis remain unchanged. Source changes only when Create is pressed.`;
      control("preview").hidden = false; setStatus("Revolve verified. Review before creating.");
    } catch (error) { if (seq === sequence) { cancel(); setStatus(`Revolve refused: ${error}`); } }
    finally { working = false; }
  });
  control("apply").addEventListener("click", async () => {
    const current = context(), draft = reviewed;
    if (working || current.busy || !draft) return;
    if (draft.path !== current.path || draft.create.revision !== current.revision) { cancel(); return; }
    working = true; setBusy(true);
    try {
      const result = await invoke("apply_revolve_create_cmd", {path: draft.path, create: draft.create, history: current.history});
      acceptHistory(result.history); await reload(draft.path, {keepParamHistory: true}); setStatus("Created verified revolve.");
    } catch (error) { setStatus(`Revolve refused: ${error}`); }
    finally { working = false; setBusy(false); cancel(); }
  });
  return {render, cancel, busy: () => working};
};
