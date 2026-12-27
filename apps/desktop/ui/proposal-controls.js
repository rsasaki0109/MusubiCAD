// ADR-154 review of a proposed change. Disposable view state; the verdict, geometry and source stay backend-owned.
const createProposalControls = ({review: reviewProposal, apply: applyProposal, chooseFile, context, clearOtherDrafts, acceptHistory, reload, setBusy, setStatus}) => {
  const control = id => document.getElementById(`proposal-${id}`);
  const view = createComparisonView("proposal");
  let state = null, reviewed = null, sequence = 0, working = false;
  function clear() { sequence++; reviewed = null; view.clear(); control("result").hidden = true; }
  // state: {document_id, revision} or null when proposals cannot be reviewed.
  function render(next) {
    clear(); state = next;
    control("open").disabled = control("review").disabled = !state;
  }
  function list(id, rows) {
    control(id).replaceChildren(...rows.map(([kind, word, text]) => {
      const item = document.createElement("li"), mark = document.createElement("strong"), words = document.createElement("span");
      item.className = kind; mark.textContent = word; words.textContent = text;
      item.append(mark, words);
      return item;
    }));
  }
  const measured = row => row.measured ? ` · would be ${row.measured}` : " · not measured";
  function show(result) {
    control("intent").textContent = result.patch.intent ?? "No purpose is given.";
    control("rationale").textContent = result.patch.rationale ?? "";
    const allowed = !result.problems.length;
    control("verdict").className = allowed && !result.removed_conditions.length ? "met" : "unmet";
    const drops = result.removed_conditions.length;
    control("verdict").textContent = allowed ? `This proposal can be applied.${drops ? ` It drops ${drops} ${drops === 1 ? "condition" : "conditions"}.` : ""}` : `This proposal cannot be applied. ${result.problems.join(" ")}`;
    list("checks", [
      ...result.removed_conditions.map(row => ["unmet", "Drops", `${row.name}: ${row.rule}${measured(row)}${row.passed ? "" : " · would not be met"}`]),
      ...result.conditions.map(row => [row.passed ? "met" : row.severity === "required" ? "unmet" : "reported", row.passed ? "Met" : "Not met", `${row.name}: ${row.rule}${measured(row)}`]),
      ...result.effects.map(row => [row.passed ? "met" : "unmet", row.passed ? "Kept" : "Broken", `Promise: ${row.effect} · ${row.message}`]),
      ...result.warnings.map(text => ["reported", "Warning", text]),
    ]);
    view.show(result.shape ?? null, result.changes, result.other_changes);
    control("no-shape").textContent = result.shape_unavailable ? `No picture: ${result.shape_unavailable}` : "";
    control("apply").disabled = !allowed;
    control("result").hidden = false;
  }
  async function review(source) {
    const current = context();
    if (working || current.busy || !current.path || !state || state.revision !== current.revision) return;
    const request = {...state, source};
    clearOtherDrafts(); clear(); const seq = sequence; working = true;
    setStatus("Trying the proposal…");
    try {
      const result = await reviewProposal({path: current.path, request});
      const now = context();
      if (seq !== sequence || now.path !== current.path || now.loadSequence !== current.loadSequence || now.revision !== request.revision || now.busy) return;
      show(result);
      reviewed = {path: current.path, request: {...state, patch: result.patch}, allowed: !result.problems.length};
      setStatus(reviewed.allowed ? "Proposal tried. Nothing is written until you apply it." : "Proposal tried. It cannot be applied.");
    } catch (error) { if (seq === sequence) { clear(); setStatus(`Proposal refused: ${error}`); } }
    finally { working = false; }
  }
  control("open").addEventListener("click", async () => {
    const path = await chooseFile();
    if (path) await review({type: "file", path});
  });
  control("form").addEventListener("submit", event => {
    event.preventDefault();
    const text = control("text").value.trim();
    if (text) review({type: "text", text}); else setStatus("Paste a proposal or open its file.");
  });
  control("text").addEventListener("input", clear);
  control("discard").addEventListener("click", clear);
  document.addEventListener("keydown", event => { if (event.key === "Escape") clear(); });
  control("apply").addEventListener("click", async () => {
    const current = context(), draft = reviewed;
    if (working || current.busy || !draft?.allowed) return;
    if (draft.path !== current.path || draft.request.revision !== current.revision) { clear(); return; }
    working = true; setBusy(true);
    try {
      const result = await applyProposal({path: draft.path, request: draft.request, history: current.history});
      acceptHistory(result.history); await reload(draft.path, {keepParamHistory: true});
      control("text").value = ""; setStatus("Applied the proposal. Undo takes it back.");
    } catch (error) { setStatus(`Proposal refused: ${error}`); }
    finally { working = false; setBusy(false); clear(); }
  });
  render(null);
  return {render, busy: () => working};
};
