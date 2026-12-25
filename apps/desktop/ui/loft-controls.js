// ADR-123 lofts. Disposable form state; source, compatibility and verification stay backend-owned.
const createLoftControls = ({plan: planCreate, apply: applyCreate, context, clearOtherDrafts, acceptHistory, reload, setBusy, setStatus}) => {
  const control = id => document.getElementById(`loft-${id}`);
  let state = null, chosen = [], reviewed = null, sequence = 0, working = false;
  const modes = {new_body: "New body", join: "Join to", cut: "Cut from"};
  const mm = value => (value * 1000).toFixed(6);
  const key = section => JSON.stringify([section.sketch_feature, section.profile_ref]);
  const find = value => state?.sections.find(section => key(section) === value);
  const outline = section => section.outline.type === "circle" ? `circle, radius ${mm(section.outline.radius_m)} mm` : `${section.outline.corners} corners`;
  const label = section => `${section.sketch_name} (${outline(section)}, at ${mm(section.height_m)} mm)`;
  function cancel() { sequence++; reviewed = null; control("preview").hidden = true; }
  function button(text, name, act) {
    const element = document.createElement("button");
    element.type = "button"; element.textContent = text; element.setAttribute("aria-label", name);
    element.addEventListener("click", () => { act(); changed(); show(); });
    return element;
  }
  function show() {
    const first = find(chosen[0]), old = control("choice").value, full = chosen.length >= (state?.max_sections ?? 0);
    // Only outlines the backend put in the same group can follow the first one.
    const open = (state?.sections ?? []).filter(section => !chosen.includes(key(section)) && (!first || section.group === first.group));
    control("choice").replaceChildren(...open.map(section => {
      const option = document.createElement("option"); option.value = key(section); option.textContent = label(section); return option;
    }));
    if (open.some(section => key(section) === old)) control("choice").value = old;
    control("add").disabled = full || !open.length;
    control("sections").replaceChildren(...chosen.map((value, index) => {
      const row = document.createElement("li"), section = find(value);
      row.append(`${label(section)} `);
      if (index) row.append(button("Up", `Move ${section.sketch_name} up`, () => { chosen.splice(index - 1, 2, value, chosen[index - 1]); }), " ");
      row.append(button("Remove", `Remove ${section.sketch_name}`, () => { chosen.splice(index, 1); }));
      return row;
    }));
    control("info").textContent = state?.sections.length ? `Add 2 to ${state.max_sections} outlines in order, from one end to the other. A smooth surface connects them.`
      : "Needs outlines on two or more parallel planes: circles, or convex polygons with parallel sides.";
    control("review").disabled = chosen.length < 2;
  }
  function render(next) {
    cancel();
    const same = state && next && state.document_id === next.document_id, old = control("mode").value;
    state = next; chosen = same ? chosen.filter(find) : [];
    control("mode").replaceChildren(...(state?.modes ?? []).map(mode => {
      const option = document.createElement("option"); option.value = mode; option.textContent = mode === "new_body" ? modes[mode] : `${modes[mode]} ${state.target_name}`; return option;
    }));
    if (state?.modes.includes(old)) control("mode").value = old;
    show();
  }
  function changed() { clearOtherDrafts(); cancel(); }
  control("choice").addEventListener("change", changed);
  control("mode").addEventListener("change", changed);
  control("name").addEventListener("input", changed);
  control("add").addEventListener("click", () => { if (find(control("choice").value)) { chosen.push(control("choice").value); changed(); show(); } });
  control("cancel").addEventListener("click", cancel);
  document.addEventListener("keydown", event => { if (event.key === "Escape") cancel(); });
  control("form").addEventListener("submit", async event => {
    event.preventDefault(); const current = context();
    if (working || current.busy || !current.path || !state || chosen.length < 2 || state.revision !== current.revision) return;
    const create = {document_id: state.document_id, revision: state.revision,
      sections: chosen.map(find).map(({sketch_feature, profile_ref}) => ({sketch_feature, profile_ref})), mode: control("mode").value, name: control("name").value.trim()};
    const target = state.target_name;
    clearOtherDrafts(); cancel(); const seq = sequence; working = true;
    setStatus("Verifying loft…");
    try {
      const plan = await planCreate({path: current.path, create});
      const now = context();
      if (seq !== sequence || now.path !== current.path || now.loadSequence !== current.loadSequence || now.revision !== create.revision || now.busy) return;
      reviewed = {path: current.path, create: plan.create};
      const cubic = value => `${(value * 1e9).toFixed(6)} mm³`, mode = plan.create.mode;
      const change = mode === "new_body" ? "" : ` ${mode === "cut" ? "Removes" : "Adds"} ${cubic(plan.changed_volume_m3)} ${mode === "cut" ? "from" : "to"} ${target}.`;
      control("effect").textContent = `${plan.create.name}: ${plan.sections.map(section => section.sketch_name).join(" → ")}. The loft has ${cubic(plan.loft_volume_m3)}.${change} Volume becomes ${cubic(plan.volume_m3)}. Geometry and required checks passed. The sketches remain unchanged. Source changes only when Create is pressed.`;
      control("preview").hidden = false; setStatus("Loft verified. Review before creating.");
    } catch (error) { if (seq === sequence) { cancel(); setStatus(`Loft refused: ${error}`); } }
    finally { working = false; }
  });
  control("apply").addEventListener("click", async () => {
    const current = context(), draft = reviewed;
    if (working || current.busy || !draft) return;
    if (draft.path !== current.path || draft.create.revision !== current.revision) { cancel(); return; }
    working = true; setBusy(true);
    try {
      const result = await applyCreate({path: draft.path, create: draft.create, history: current.history});
      acceptHistory(result.history); chosen = []; await reload(draft.path, {keepParamHistory: true}); setStatus("Created verified loft.");
    } catch (error) { setStatus(`Loft refused: ${error}`); }
    finally { working = false; setBusy(false); cancel(); }
  });
  return {render, cancel, busy: () => working};
};
