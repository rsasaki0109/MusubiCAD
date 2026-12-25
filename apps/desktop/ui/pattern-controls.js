// ADR-122 patterns. Disposable form state; source, placement and verification stay backend-owned.
const createPatternControls = ({plan: planCreate, apply: applyCreate, context, clearOtherDrafts, acceptHistory, reload, setBusy, setStatus}) => {
  const control = id => document.getElementById(`pattern-${id}`);
  let state = null, reviewed = null, sequence = 0, working = false;
  const mm = value => (value * 1000).toFixed(6);
  const point = values => values.map(mm).join(", ");
  const key = choice => JSON.stringify([choice.source_feature, choice.target_feature]);
  const chosen = () => state?.choices.find(choice => key(choice) === control("source").value);
  function cancel() { sequence++; reviewed = null; control("preview").hidden = true; }
  function showChoice() {
    const choice = chosen(), linear = control("layout").value === "linear";
    control("direction-label").hidden = control("spacing-label").hidden = !linear;
    control("info").textContent = !choice ? "Needs two separate solids: a body, then a new-body extrusion that is not used yet."
      : `${choice.source_name}: ${(choice.source_volume_m3 * 1e9).toFixed(6)} mm³, centre ${point(choice.source_center_m)} mm.${linear ? "" : ` Turns around the vertical axis at X, Y = ${point(choice.axis_origin_m.slice(0, 2))} mm, the middle of ${choice.target_name}.`}`;
    control("review").disabled = !choice;
  }
  function render(next) {
    cancel();
    const old = state && next && state.document_id === next.document_id ? control("source").value : null;
    state = next; control("source").replaceChildren();
    for (const choice of state?.choices ?? []) {
      const option = document.createElement("option");
      option.value = key(choice); option.textContent = `${choice.source_name} on ${choice.target_name}`;
      control("source").append(option);
    }
    if (state?.choices.some(choice => key(choice) === old)) control("source").value = old;
    if (state) control("count").max = state.max_count;
    showChoice();
  }
  function changed() { clearOtherDrafts(); cancel(); showChoice(); }
  for (const id of ["source", "mode", "layout", "direction"]) control(id).addEventListener("change", changed);
  for (const id of ["spacing", "count", "name"]) control(id).addEventListener("input", changed);
  control("cancel").addEventListener("click", cancel);
  document.addEventListener("keydown", event => { if (event.key === "Escape") cancel(); });
  control("form").addEventListener("submit", async event => {
    event.preventDefault(); const current = context(), choice = chosen();
    if (working || current.busy || !current.path || !choice || state.revision !== current.revision) return;
    const layout = control("layout").value === "linear"
      ? {type: "linear", direction: control("direction").value, spacing: control("spacing").value.trim()} : {type: "circular"};
    const create = {document_id: state.document_id, revision: state.revision, source_feature: choice.source_feature, target_feature: choice.target_feature,
      mode: control("mode").value, layout, count: control("count").valueAsNumber, name: control("name").value.trim()};
    clearOtherDrafts(); cancel(); const seq = sequence; working = true;
    setStatus("Verifying pattern…");
    try {
      const plan = await planCreate({path: current.path, create});
      const now = context();
      if (seq !== sequence || now.path !== current.path || now.loadSequence !== current.loadSequence || now.revision !== create.revision || now.busy) return;
      reviewed = {path: current.path, create: plan.create};
      const cut = plan.create.mode === "cut", centers = plan.copy_centers_m;
      const place = plan.spacing_m === null ? `every ${(360 / plan.create.count).toFixed(3)}° around X, Y = ${point(plan.choice.axis_origin_m.slice(0, 2))} mm`
        : `every ${mm(plan.spacing_m)} mm (${plan.create.layout.spacing}) along ${plan.create.layout.direction.toUpperCase()}`;
      control("effect").textContent = `${plan.create.name}: ${plan.create.count} copies of ${plan.choice.source_name} ${cut ? "cut from" : "joined to"} ${plan.choice.target_name}, ${place}. Each ${cut ? "removes" : "adds"} ${(plan.volume_per_copy_m3 * 1e9).toFixed(6)} mm³; the last is centred at ${point(centers[centers.length - 1])} mm. Volume becomes ${(plan.volume_m3 * 1e9).toFixed(6)} mm³. Copies do not meet each other. Geometry and required checks passed. Source changes only when Create is pressed.`;
      control("preview").hidden = false; setStatus("Pattern verified. Review before creating.");
    } catch (error) { if (seq === sequence) { cancel(); setStatus(`Pattern refused: ${error}`); } }
    finally { working = false; }
  });
  control("apply").addEventListener("click", async () => {
    const current = context(), draft = reviewed;
    if (working || current.busy || !draft) return;
    if (draft.path !== current.path || draft.create.revision !== current.revision) { cancel(); return; }
    working = true; setBusy(true);
    try {
      const result = await applyCreate({path: draft.path, create: draft.create, history: current.history});
      acceptHistory(result.history); await reload(draft.path, {keepParamHistory: true}); setStatus("Created verified pattern.");
    } catch (error) { setStatus(`Pattern refused: ${error}`); }
    finally { working = false; setBusy(false); cancel(); }
  });
  return {render, cancel, busy: () => working};
};
