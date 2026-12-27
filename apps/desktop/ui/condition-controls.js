// ADR-153 conditions a part must meet. Disposable form state; measuring, verdicts and source stay backend-owned.
const createConditionControls = ({plan: planEdit, apply: applyEdit, context, clearOtherDrafts, acceptHistory, reload, setBusy, setStatus}) => {
  const control = id => document.getElementById(`condition-${id}`);
  const FIELDS = {mass_at_most: ["max"], size_within: ["x", "y", "z"], length_range: ["parameter", "min", "max"]};
  let state = null, reviewed = null, sequence = 0, working = false;
  const required = row => row.severity === "required";
  const input = (type, field) => control(`${type}-${field}`);
  function cancel() { sequence++; reviewed = null; control("preview").hidden = true; }
  function describe(row) {
    return `${row.name}: ${row.rule}${row.measured ? ` · now ${row.measured}` : " · not measured"}${required(row) ? "" : " · only reports"}`;
  }
  function showFields() {
    for (const type of Object.keys(FIELDS)) control(type).hidden = type !== control("type").value;
    control("review").disabled = !state || (control("type").value === "length_range" && !input("length_range", "parameter").value);
  }
  // state: {document_id, revision, conditions, parameters} or null when conditions cannot be set.
  function render(next) {
    cancel(); state = next;
    const rows = state?.conditions ?? [];
    control("list").replaceChildren(...rows.map(row => {
      const item = document.createElement("li"), mark = document.createElement("strong"), text = document.createElement("span"), remove = document.createElement("button");
      item.className = row.passed ? "met" : required(row) ? "unmet" : "reported";
      mark.textContent = row.passed ? "Met" : "Not met";
      text.textContent = describe(row);
      remove.type = "button"; remove.textContent = "Remove"; remove.setAttribute("aria-label", `Remove ${row.name}`);
      remove.addEventListener("click", () => review({type: "remove", id: row.id}));
      item.append(mark, text, remove);
      return item;
    }));
    const failed = rows.filter(row => !row.passed).length;
    control("info").textContent = !state ? "Conditions can be set for a part."
      : !rows.length ? "None yet. A change that breaks a condition that must hold is refused before anything is written."
      : failed ? `${failed} of ${rows.length} not met.` : `All ${rows.length} met.`;
    const old = input("length_range", "parameter").value;
    input("length_range", "parameter").replaceChildren(...(state?.parameters ?? []).map(name => {
      const option = document.createElement("option"); option.value = option.textContent = name; return option;
    }));
    if (state?.parameters.includes(old)) input("length_range", "parameter").value = old;
    showFields();
  }
  async function review(edit) {
    const current = context();
    if (working || current.busy || !current.path || !state || state.revision !== current.revision) return;
    const request = {document_id: state.document_id, revision: state.revision, edit};
    clearOtherDrafts(); cancel(); const seq = sequence; working = true;
    setStatus("Checking the condition…");
    try {
      const plan = await planEdit({path: current.path, request});
      const now = context();
      if (seq !== sequence || now.path !== current.path || now.loadSequence !== current.loadSequence || now.revision !== request.revision || now.busy) return;
      reviewed = {path: current.path, request: plan.request};
      const adds = edit.type === "add";
      control("effect").textContent = `${adds ? "Add" : "Remove"} ${describe(plan.condition)}. ${plan.condition.passed ? "The part meets it." : "The part does not meet it."} The shape does not change.`;
      control("apply").textContent = adds ? "Add condition" : "Remove condition";
      control("preview").hidden = false; setStatus("Condition checked. Review before applying.");
    } catch (error) { if (seq === sequence) { cancel(); setStatus(`Condition refused: ${error}`); } }
    finally { working = false; }
  }
  function changed() { clearOtherDrafts(); cancel(); showFields(); }
  for (const id of ["type", "severity"]) control(id).addEventListener("change", changed);
  control("form").addEventListener("input", changed);
  control("cancel").addEventListener("click", cancel);
  document.addEventListener("keydown", event => { if (event.key === "Escape") cancel(); });
  control("form").addEventListener("submit", event => {
    event.preventDefault();
    const type = control("type").value;
    const rule = {type, ...Object.fromEntries(FIELDS[type].map(field => [field, input(type, field).value.trim()]))};
    review({type: "add", name: control("name").value.trim(), severity: control("severity").value, rule});
  });
  control("apply").addEventListener("click", async () => {
    const current = context(), draft = reviewed;
    if (working || current.busy || !draft) return;
    if (draft.path !== current.path || draft.request.revision !== current.revision) { cancel(); return; }
    working = true; setBusy(true);
    try {
      const result = await applyEdit({path: draft.path, request: draft.request, history: current.history});
      acceptHistory(result.history); await reload(draft.path, {keepParamHistory: true});
      setStatus(draft.request.edit.type === "add" ? "Added condition." : "Removed condition.");
    } catch (error) { setStatus(`Condition refused: ${error}`); }
    finally { working = false; setBusy(false); cancel(); }
  });
  render(null);
  return {render, cancel, busy: () => working};
};
