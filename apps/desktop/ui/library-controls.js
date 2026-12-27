// ADR-114 Libraries panel. Disposable form state only: the catalogue, pins,
// admission, placement maths, verification and history stay backend-owned.
const createLibraryControls = ({invoke, context, clearOtherDrafts, acceptHistory, reload, setBusy, setStatus}) => {
  const control = id => document.getElementById("library-" + id);
  let state = null, path = null, loadSequence = null, sequence = 0, working = false;
  let reviewedInsert = null, reviewedOverride = null;
  // The user's choices survive a reload of the same document (after Apply,
  // Undo or Refresh); a different document starts fresh.
  let kept = {};
  const mm = value => (value * 1000).toFixed(6);
  const mm3 = value => (value * 1e9).toFixed(6);
  const point = values => values.map(mm).join(", ");
  const warned = plan => (plan.warnings ?? []).map(w => ` Warning: ${w.message}`).join("");
  const describeOverrides = overrides => {
    const entries = Object.entries(overrides ?? {});
    return entries.length ? entries.map(([name, value]) => `${name} = ${value}`).join(", ") : "library defaults";
  };
  const entry = () => state?.entries.find(e => e.reference === control("entry").value);
  const component = () => state?.components.find(c => c.instances.some(i => i.instance === control("instance").value));
  const instance = () => component()?.instances.find(i => i.instance === control("instance").value);
  const exposedFor = reference => state?.entries.find(e => e.reference === reference)?.entry.exposed_parameters ?? [];
  const rangeText = p => p.allowed?.length ? p.allowed.join(" | ") : `${p.min} to ${p.max}`;

  function cancel() {
    sequence++; reviewedInsert = null; reviewedOverride = null;
    control("insert-preview").hidden = true; control("override-preview").hidden = true;
  }
  function changed() { clearOtherDrafts(); cancel(); }
  function fill(select, items, preferred = select.value) {
    const old = preferred; select.replaceChildren();
    for (const [value, label] of items) {
      const option = document.createElement("option"); option.value = value; option.textContent = label; select.append(option);
    }
    if (items.some(([value]) => value === old)) select.value = old;
  }
  // One value control per exposed parameter: a list for allowed values, a
  // text field showing the range otherwise. "" means the library default.
  function valueControl(parameter, current, id) {
    let input;
    if (parameter.allowed?.length) {
      input = document.createElement("select");
      fill(input, [["", "Library default"], ...parameter.allowed.map(v => [v, v])]);
      input.value = current ?? "";
    } else {
      input = document.createElement("input");
      input.placeholder = `Library default (${rangeText(parameter)})`;
      input.value = current ?? "";
    }
    input.id = id; input.dataset.parameter = parameter.name;
    input.setAttribute("aria-label", `${parameter.name} (${parameter.unit})`);
    input.addEventListener(input.tagName === "SELECT" ? "change" : "input", changed);
    return input;
  }

  function showLibraries() {
    const list = control("list"); list.replaceChildren();
    for (const library of state?.libraries ?? []) {
      const item = document.createElement("li");
      const name = library.name && library.name !== library.nickname ? `${library.nickname} (${library.name})` : library.nickname;
      const count = library.entries.length === 1 ? "1 entry" : `${library.entries.length} entries`;
      item.textContent = library.error ? `${name}: unreadable: ${library.error}`
        : library.pin_ok ? `${name}: pin verified, ${count}`
        : `${name}: pin is stale. Review the library change, then run: musubicad lib pin ${library.nickname}`;
      item.className = library.pin_ok && !library.error ? "library-pin-ok" : "library-pin-stale";
      list.append(item);
    }
    control("unavailable").hidden = !state?.unavailable;
    control("unavailable").textContent = state?.unavailable ? `No libraries: ${state.unavailable}` : "";
  }
  function showCatalogue() {
    const needle = control("search").value.trim().toLowerCase();
    const matches = (state?.entries ?? []).filter(e => !needle || [e.reference, e.entry.description, ...(e.entry.tags ?? [])]
      .some(text => (text ?? "").toLowerCase().includes(needle)));
    fill(control("entry"), matches.map(e => [e.reference, `${e.reference}${e.pin_ok ? "" : " (stale pin)"}`]), kept.entry);
    showEntry();
  }
  function showEntry() {
    const e = entry(), holder = control("insert-params"); holder.replaceChildren();
    if (e) {
      control("entry-info").textContent = `${e.entry.description}${e.entry.tags?.length ? ` Tags: ${e.entry.tags.join(", ")}.` : ""}`;
      for (const parameter of e.entry.exposed_parameters ?? []) {
        const label = document.createElement("label");
        label.append(`${parameter.name} (${parameter.unit}; ${rangeText(parameter)}) `, valueControl(parameter, null, `library-insert-param-${parameter.name}`));
        holder.append(label);
      }
    } else {
      control("entry-info").textContent = state?.entries.length ? "No entry matches the search." : "";
    }
    control("insert-review").disabled = !e;
  }
  function showInstances() {
    const items = [];
    for (const c of state?.components ?? []) for (const i of c.instances) items.push([i.instance, `${i.name} · ${c.reference}`]);
    fill(control("instance"), items, kept.instance);
    showInstance();
  }
  function showInstance() {
    const c = component(), i = instance();
    fill(control("override-name"), (c ? exposedFor(c.reference) : []).map(p => [p.name, `${p.name} (${p.unit})`]), kept.overrideName);
    control("override-info").textContent = i ? `Current: ${describeOverrides(i.parameter_overrides)}.` : "No library instances in this assembly.";
    showOverrideValue();
  }
  function showOverrideValue() {
    const c = component(), i = instance(), holder = control("override-value-holder"); holder.replaceChildren();
    const parameter = c ? exposedFor(c.reference).find(p => p.name === control("override-name").value) : null;
    if (parameter) holder.append(valueControl(parameter, i?.parameter_overrides?.[parameter.name], "library-override-value"));
    control("override-review").disabled = !parameter;
  }
  function render(next, nextPath = null, nextLoad = null) {
    cancel();
    if (next && nextPath !== kept.path) kept = {path: nextPath};
    state = next; path = nextPath; loadSequence = nextLoad;
    control("panel").hidden = !state;
    showLibraries(); showCatalogue(); showInstances();
  }
  function stale(seq, current, revision) {
    const now = context();
    return seq !== sequence || now.path !== current.path || now.loadSequence !== current.loadSequence || state?.revision !== revision || now.busy;
  }
  function ready() {
    const current = context();
    if (working || current.busy || !state || current.path !== path || current.loadSequence !== loadSequence) return null;
    return current;
  }
  const literal = (id, unitId) => {
    const value = control(id).value.trim();
    return /^[-+]?(\d+\.?\d*|\.\d+)([eE][-+]?\d+)?$/.test(value) ? `${value} ${control(unitId).value}` : value;
  };

  control("search").addEventListener("input", () => { changed(); showCatalogue(); });
  control("entry").addEventListener("change", () => { kept.entry = control("entry").value; changed(); showEntry(); });
  control("instance").addEventListener("change", () => { kept.instance = control("instance").value; changed(); showInstance(); });
  control("override-name").addEventListener("change", () => { kept.overrideName = control("override-name").value; changed(); showOverrideValue(); });
  for (const id of ["insert-name", "x", "y", "z", "rx", "ry", "rz"]) control(id).addEventListener("input", changed);
  for (const id of ["length-unit", "angle-unit"]) control(id).addEventListener("change", changed);
  control("insert-cancel").addEventListener("click", cancel);
  control("override-cancel").addEventListener("click", cancel);
  document.addEventListener("keydown", event => { if (event.key === "Escape") cancel(); });

  control("insert-form").addEventListener("submit", async event => {
    event.preventDefault();
    const current = ready(), e = entry();
    if (!current || !e) return;
    const parameter_overrides = {};
    for (const input of control("insert-params").querySelectorAll("[data-parameter]")) {
      if (input.value.trim()) parameter_overrides[input.dataset.parameter] = input.value.trim();
    }
    const insert = {revision: state.revision, reference: e.reference, name: control("insert-name").value.trim(),
      translation: ["x", "y", "z"].map(id => literal(id, "length-unit")),
      rotation: ["rx", "ry", "rz"].map(id => literal(id, "angle-unit")), parameter_overrides};
    clearOtherDrafts(); cancel(); const seq = sequence; working = true;
    setStatus("Verifying library insert…");
    try {
      const plan = await invoke("plan_library_insert_cmd", {path: current.path, insert});
      if (stale(seq, current, insert.revision)) return;
      reviewedInsert = {path: current.path, insert: plan.insert};
      const line = plan.bom_line;
      control("insert-effect").textContent = `${plan.insert.name}: ${plan.bom_line.reference} as ${plan.instance_id} of ${plan.component_id}${plan.reuses_component ? " (existing component)" : " (new component)"}, ${describeOverrides(line.parameter_overrides)}. Volume ${mm3(plan.volume_m3)} mm³; bounds (${point(plan.bounds_min_m)}) to (${point(plan.bounds_max_m)}) mm. BOM line ${line.quantity_before === 0 ? "is new" : `grows from ${line.quantity_before}`} to ${line.quantity_after}. Pinned library revision verified; the assembly regenerates. Source changes only when Insert is pressed.${warned(plan)}`;
      control("insert-preview").hidden = false; setStatus("Library insert verified. Review before inserting.");
    } catch (error) { if (seq === sequence) { cancel(); setStatus(`Library insert refused: ${error}`); } }
    finally { working = false; }
  });
  control("insert-apply").addEventListener("click", async () => {
    const current = ready(), draft = reviewedInsert;
    if (!current || !draft) return;
    if (draft.path !== current.path || draft.insert.revision !== state.revision) { cancel(); return; }
    working = true; setBusy(true);
    try {
      const result = await invoke("apply_library_insert_cmd", {path: draft.path, insert: draft.insert, history: current.history});
      acceptHistory(result.history); await reload(draft.path, {keepParamHistory: true}); setStatus("Inserted verified library part.");
    } catch (error) { setStatus(`Library insert refused: ${error}`); }
    finally { working = false; setBusy(false); cancel(); }
  });

  control("override-form").addEventListener("submit", async event => {
    event.preventDefault();
    const current = ready(), i = instance(), input = document.getElementById("library-override-value");
    if (!current || !i || !input) return;
    const value = input.value.trim();
    const edit = {revision: state.revision, instance: i.instance, name: control("override-name").value, value: value === "" ? null : value};
    clearOtherDrafts(); cancel(); const seq = sequence; working = true;
    setStatus("Verifying library override…");
    try {
      const plan = await invoke("plan_library_override_cmd", {path: current.path, edit});
      if (stale(seq, current, edit.revision)) return;
      reviewedOverride = {path: current.path, edit: plan.edit};
      const side = (label, s) => `${label}: ${describeOverrides(s.parameter_overrides)}${s.volume_m3 === undefined || s.volume_m3 === null ? s.error ? ` (does not regenerate: ${s.error})` : "" : `, volume ${mm3(s.volume_m3)} mm³, bounds (${point(s.bounds_min_m)}) to (${point(s.bounds_max_m)}) mm`}`;
      const from = plan.bom_line_before, to = plan.bom_line_after;
      control("override-effect").textContent = plan.no_op ? `${i.name}: ${edit.name} is already ${value === "" ? "the library default" : value}. Nothing changes.`
        : `${i.name}. ${side("Before", plan.before)}. ${side("After", plan.after)}. BOM: leaves the ${describeOverrides(from.parameter_overrides)} line (${from.quantity_before} to ${from.quantity_after}) and joins the ${describeOverrides(to.parameter_overrides)} line (${to.quantity_before} to ${to.quantity_after}). Source changes only when Apply is pressed.${warned(plan)}`;
      control("override-apply").disabled = plan.no_op;
      control("override-preview").hidden = false; setStatus(plan.no_op ? "Library override unchanged." : "Library override verified. Review before applying.");
    } catch (error) { if (seq === sequence) { cancel(); setStatus(`Library override refused: ${error}`); } }
    finally { working = false; }
  });
  control("override-apply").addEventListener("click", async () => {
    const current = ready(), draft = reviewedOverride;
    if (!current || !draft) return;
    if (draft.path !== current.path || draft.edit.revision !== state.revision) { cancel(); return; }
    working = true; setBusy(true);
    try {
      const result = await invoke("apply_library_override_cmd", {path: draft.path, edit: draft.edit, history: current.history});
      acceptHistory(result.history); await reload(draft.path, {keepParamHistory: true}); setStatus("Applied verified library override.");
    } catch (error) { setStatus(`Library override refused: ${error}`); }
    finally { working = false; setBusy(false); cancel(); }
  });
  render(null);
  return {render, cancel, busy: () => working, state: () => state};
};
