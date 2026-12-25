// ADR-125 sweeps. Disposable form state; source, geometry and verification stay backend-owned.
const createSweepControls = ({plan: planCreate, apply: applyCreate, context, clearOtherDrafts, acceptHistory, reload, setBusy, setStatus}) => {
  const control = id => document.getElementById(`sweep-${id}`);
  let state = null, reviewed = null, sequence = 0, working = false;
  const modes = {new_body: "New body", join: "Join to", cut: "Cut from"};
  const mm = value => (value * 1000).toFixed(6);
  const key = ({sketch_feature, profile_ref, path_sketch_feature}) => JSON.stringify({sketch_feature, profile_ref, path_sketch_feature});
  function cancel() { sequence++; reviewed = null; control("preview").hidden = true; }
  function fill(id, options) {
    const old = control(id).value;
    control(id).replaceChildren(...options.map(([value, text]) => {
      const option = document.createElement("option"); option.value = value; option.textContent = text; return option;
    }));
    if (options.some(([value]) => value === old)) control(id).value = old;
  }
  function render(next) {
    cancel(); state = next;
    const choices = state?.choices ?? [];
    fill("choice", choices.map(choice => [key(choice), `${choice.sketch_name} along ${choice.path_name} (${mm(choice.length_m)} mm)`]));
    fill("mode", (state?.modes ?? []).map(mode => [mode, mode === "new_body" ? modes[mode] : `${modes[mode]} ${state.target_name}`]));
    control("info").textContent = choices.length ? "Moves an outline along a path. Corners of the path need smooth arcs."
      : "Needs a closed outline, and a second sketch with an open path of lines and arcs that starts on the outline's plane at a right angle.";
    control("review").disabled = !choices.length;
  }
  function changed() { clearOtherDrafts(); cancel(); }
  for (const id of ["choice", "mode"]) control(id).addEventListener("change", changed);
  control("name").addEventListener("input", changed);
  control("cancel").addEventListener("click", cancel);
  document.addEventListener("keydown", event => { if (event.key === "Escape") cancel(); });
  control("form").addEventListener("submit", async event => {
    event.preventDefault(); const current = context();
    if (working || current.busy || !current.path || !state?.choices.length || state.revision !== current.revision) return;
    const create = {document_id: state.document_id, revision: state.revision,
      ...JSON.parse(control("choice").value), mode: control("mode").value, name: control("name").value.trim()};
    const target = state.target_name;
    clearOtherDrafts(); cancel(); const seq = sequence; working = true;
    setStatus("Verifying sweep…");
    try {
      const plan = await planCreate({path: current.path, create});
      const now = context();
      if (seq !== sequence || now.path !== current.path || now.loadSequence !== current.loadSequence || now.revision !== create.revision || now.busy) return;
      reviewed = {path: current.path, create: plan.create};
      const cubic = value => `${(value * 1e9).toFixed(6)} mm³`, mode = plan.create.mode;
      const change = mode === "new_body" ? "" : ` ${mode === "cut" ? "Removes" : "Adds"} ${cubic(plan.changed_volume_m3)} ${mode === "cut" ? "from" : "to"} ${target}.`;
      control("effect").textContent = `${plan.create.name}: ${plan.choice.sketch_name} along ${plan.choice.path_name}, ${mm(plan.choice.length_m)} mm long. The sweep has ${cubic(plan.sweep_volume_m3)}.${change} Volume becomes ${cubic(plan.volume_m3)}. Geometry and required checks passed. The sketches remain unchanged. Source changes only when Create is pressed.`;
      control("preview").hidden = false; setStatus("Sweep verified. Review before creating.");
    } catch (error) { if (seq === sequence) { cancel(); setStatus(`Sweep refused: ${error}`); } }
    finally { working = false; }
  });
  control("apply").addEventListener("click", async () => {
    const current = context(), draft = reviewed;
    if (working || current.busy || !draft) return;
    if (draft.path !== current.path || draft.create.revision !== current.revision) { cancel(); return; }
    working = true; setBusy(true);
    try {
      const result = await applyCreate({path: draft.path, create: draft.create, history: current.history});
      acceptHistory(result.history); await reload(draft.path, {keepParamHistory: true}); setStatus("Created verified sweep.");
    } catch (error) { setStatus(`Sweep refused: ${error}`); }
    finally { working = false; setBusy(false); cancel(); }
  });
  return {render, cancel, busy: () => working};
};
