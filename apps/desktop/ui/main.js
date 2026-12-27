const { invoke } = window.__TAURI__.core;
const { open, save } = window.__TAURI__.dialog;
const { listen } = window.__TAURI__.event;

const preview = document.getElementById("preview");
const previewFrame = document.getElementById("preview-frame");
const previewSyncBadge = document.getElementById("preview-sync-badge");
const highlightOverlay = document.getElementById("highlight-overlay");
const status = document.getElementById("status");
const docInfo = document.getElementById("doc-info");
const previewInfo = document.getElementById("preview-info");
const selectionInfo = document.getElementById("selection-info");
const regenerationInfo = document.getElementById("regeneration-info");
const intentInfo = document.getElementById("intent-info");
const intentHint = document.getElementById("intent-hint");
const parametersPanel = document.getElementById("parameters");
const warningsPanel = document.getElementById("document-warnings");
const templateSelect = document.getElementById("template-select");
const openBtn = document.getElementById("open-btn");
const refreshBtn = document.getElementById("refresh-btn");
const undoBtn = document.getElementById("undo-btn");
const redoBtn = document.getElementById("redo-btn");
const viewportBtn = document.getElementById("viewport-btn");
const createBtn = document.getElementById("create-btn");

let documentLoadSequence = 0;
let previewSelectionFrame = null;
let selectedBinding = null;
let selectedFrame = null;
let featureTree = null;
let reviewedFeatureEdit = null;
let featureBusy = false;
let documentMutationBusy = false;
let featureReviewSequence = 0;
let currentPath = null;
let parameterRows = [];
// The backend owns complete document snapshots. The UI treats this value as
// opaque and only consumes the capability flags returned beside it.
let documentHistoryState = null;

const PREVIEW_WIDTH = 960;
const PREVIEW_HEIGHT = 540;

function setStatus(message) {
  status.textContent = message;
}

function renderInfo(container, entries) {
  container.replaceChildren();
  for (const [label, value] of entries) {
    const dt = document.createElement("dt");
    dt.textContent = label;
    const dd = document.createElement("dd");
    dd.textContent = String(value);
    container.append(dt, dd);
  }
}

function formatVec3(values) {
  return values.map((v) => v.toFixed(4)).join(", ");
}

// One item per line; the panel's `dd` keeps the line breaks.
function formatList(items) {
  return items && items.length ? items.join("\n") : "—";
}

// Where the document stops regenerating, from the same read-only backend
// query as `musubicad intent <path> regen`.
function renderRegeneration(result) {
  const failure = result.failure;
  const entries = [["Kernel", result.kernel]];
  if (failure) {
    entries.push(
      ["Status", `failed at ${failure.stage.replaceAll("_", " ")}`],
      ["Failing node", failure.node ?? "—"],
      ["Error", failure.error],
      ["Blocked", formatList(failure.blocked_features)],
      ["Not reached", formatList(failure.not_reached_features)],
      ["Completed", `${failure.completed_features.length} features`],
    );
  } else {
    entries.push(["Status", "regenerated"]);
  }
  if (result.body_feature) {
    entries.push([failure ? "Upstream body" : "Body", result.body_feature]);
  }
  if (result.mass_kg != null) {
    entries.push(["Mass (kg)", result.mass_kg.toFixed(4)]);
  }
  renderInfo(regenerationInfo, entries);
  regenerationInfo.classList.toggle("failed", Boolean(failure));
}

// Replaces the preview image when there is nothing to draw. The backend tells a
// part without a body (regenerated, no body feature) from one that failed.
function previewGap(regeneration, reason) {
  const failure = regeneration?.failure;
  if (failure) {
    return { failed: true, title: "This part could not be built", detail: failure.error };
  }
  if (regeneration && !regeneration.body_feature) {
    return {
      failed: false,
      title: "No solid body yet",
      detail: "Draw a closed sketch, then extrude or revolve it.",
    };
  }
  return { failed: true, title: "Preview unavailable", detail: String(reason) };
}

function renderPreviewGap(gap) {
  const message = document.getElementById("preview-message");
  message.replaceChildren();
  if (gap) {
    const title = document.createElement("strong");
    title.textContent = gap.title;
    const detail = document.createElement("span");
    detail.textContent = gap.detail;
    message.append(title, detail);
  }
  message.classList.toggle("failed", Boolean(gap?.failed));
  message.hidden = !gap;
  preview.hidden = Boolean(gap);
  document.getElementById("pick-hint").hidden = Boolean(gap);
}

function renderRegenerationUnavailable(error) {
  renderInfo(regenerationInfo, [["Status", `unavailable: ${error}`]]);
  regenerationInfo.classList.remove("failed");
}

function renderParameterIntent(item) {
  const parameter = item.parameter;
  const value = parameter.value_m == null ? "" : ` = ${parameter.value_m} m`;
  intentHint.hidden = true;
  renderInfo(intentInfo, [
    ["Parameter", `${parameter.name} (${parameter.expr}${value})`],
    ["Driven by", formatList(item.driven_by)],
    ["Drives", formatList(item.drives_parameters)],
    ["Sketches", formatList(item.sketches)],
    ["Directly affects", formatList(item.directly_affected_features)],
    ["Regenerates", formatList(item.predicted_dirty_features)],
    ["Assertions", formatList(item.assertions)],
  ]);
}

function renderReferenceIntent(item) {
  const reference = item.reference;
  intentHint.hidden = true;
  renderInfo(intentInfo, [
    ["Reference", reference.ref_id],
    ["Created by", `${reference.created_by} (${reference.role ?? "—"})`],
    ["Features", formatList(item.consuming_features)],
    ["Mates", formatList(item.consuming_mates)],
    ["Regenerates", formatList(item.predicted_dirty_features)],
    ["Assertions", formatList(item.assertions)],
  ]);
}

function clearIntent() {
  intentHint.hidden = false;
  renderInfo(intentInfo, []);
}

async function showParameterIntent(row) {
  const item = await invoke("inspect_parameter_intent_cmd", {
    path: currentPath,
    id: row.id,
  });
  renderParameterIntent(item);
  setStatus(`Intent: ${row.name}`);
}

async function showReferenceIntent(refId) {
  const item = await invoke("inspect_reference_intent_cmd", {
    path: currentPath,
    reference: refId,
  });
  renderReferenceIntent(item);
}

function previewImageCoords(event) {
  const rect = preview.getBoundingClientRect();
  const naturalW = preview.naturalWidth || PREVIEW_WIDTH;
  const naturalH = preview.naturalHeight || PREVIEW_HEIGHT;
  const scale = Math.min(rect.width / naturalW, rect.height / naturalH);
  const renderW = naturalW * scale;
  const renderH = naturalH * scale;
  const offsetX = (rect.width - renderW) / 2;
  const offsetY = (rect.height - renderH) / 2;
  const x = ((event.clientX - rect.left - offsetX) / renderW) * naturalW;
  const y = ((event.clientY - rect.top - offsetY) / renderH) * naturalH;
  if (x < 0 || y < 0 || x > naturalW || y > naturalH) {
    return null;
  }
  return { x, y };
}

function filterExistingParameterIds(ids) {
  const available = new Set(parameterRows.map((row) => row.id));
  return ids.filter((id) => available.has(id));
}

function relatedParameterCandidates(selection) {
  if (selection.kind === "none") {
    return [];
  }
  if (selection.kind === "sketch_line") {
    if (selection.sketch_id === "sketch:profile") {
      return [
        "param:inner_radius",
        "param:outer_radius",
        "param:height",
        "param:revolve_angle",
      ];
    }
    return ["param:width", "param:height"];
  }

  const feature = selection.inferred_feature_id ?? "";
  const role = selection.face_role ?? "";

  if (feature.includes("revolve")) {
    return [
      "param:revolve_angle",
      "param:outer_radius",
      "param:inner_radius",
      "param:height",
    ];
  }
  if (feature.includes("hole") || role === "cylindrical") {
    return ["param:hole_diameter", "param:hole_pitch", "param:thickness"];
  }
  if (feature.includes("boss")) {
    return ["param:hole_diameter", "param:boss_height", "param:thickness"];
  }
  if (feature.includes("pattern") || feature.includes("pin_row") || feature.includes("hole_row")) {
    return ["param:hole_pitch", "param:hole_diameter"];
  }
  if (feature.includes("mirror")) {
    return ["param:hole_pitch", "param:width"];
  }
  if (feature.includes("fillet")) {
    return ["param:fillet_radius"];
  }
  if (feature.includes("chamfer")) {
    return ["param:chamfer_distance"];
  }
  if (feature.includes("extrude")) {
    if (role === "top" || role === "bottom") {
      return ["param:thickness"];
    }
    if (role === "+x" || role === "-x") {
      return ["param:width"];
    }
    if (role === "+y" || role === "-y") {
      return ["param:height"];
    }
    return ["param:width", "param:height", "param:thickness"];
  }
  return [];
}

function relatedParameterIds(selection, summary) {
  if (summary?.related_parameter_ids?.length) {
    return summary.related_parameter_ids;
  }
  return filterExistingParameterIds(relatedParameterCandidates(selection));
}

let paramFocusTimer = null;

function clearParameterFocus() {
  for (const row of parametersPanel.querySelectorAll(".param-row.related")) {
    row.classList.remove("related");
  }
  if (paramFocusTimer) {
    clearTimeout(paramFocusTimer);
    paramFocusTimer = null;
  }
}

function focusRelatedParameters(ids) {
  clearParameterFocus();
  if (!ids.length) {
    return [];
  }

  const names = [];
  let firstInput = null;
  for (const id of ids) {
    const input = document.getElementById(`param-${id}`);
    if (!input) {
      continue;
    }
    const row = input.closest(".param-row");
    if (row) {
      row.classList.add("related");
    }
    const rowData = parameterRows.find((entry) => entry.id === id);
    if (rowData) {
      names.push(rowData.name);
    }
    if (!firstInput) {
      firstInput = input;
    }
  }

  if (firstInput) {
    firstInput.scrollIntoView({ block: "nearest", behavior: "smooth" });
    firstInput.focus({ preventScroll: true });
  }

  paramFocusTimer = setTimeout(clearParameterFocus, 8000);
  return names;
}

function renderSelection(summary) {
  const entries = [
    ["Pixel", `${summary.x.toFixed(1)}, ${summary.y.toFixed(1)}`],
    ["Kind", summary.selection.kind ?? "none"],
  ];

  if (summary.selection.kind === "sketch_line") {
    const line = summary.selection;
    entries.push(
      ["Line index", line.line_index],
      ["Sketch", line.sketch_id ?? "—"],
      ["Entity", line.entity_id ?? "—"],
      ["Entity kind", line.entity_kind ?? "—"],
      ["Construction", line.construction],
      ["Start (m)", formatVec3(line.start_m)],
      ["End (m)", formatVec3(line.end_m)],
    );
  } else if (summary.selection.kind === "solid_triangle") {
    const solid = summary.selection;
    entries.push(
      ["Triangle", solid.triangle_index],
      ["Face group", solid.face_group_index ?? "—"],
      ["Face role", solid.face_role ?? "—"],
      ["Kernel face", solid.kernel_face_id ?? "—"],
      ["Feature", solid.inferred_feature_id ?? "—"],
      ["Topo ref", solid.inferred_topo_ref_id ?? "—"],
    );
    if (solid.face_centroid_m) {
      entries.push(["Centroid (m)", formatVec3(solid.face_centroid_m)]);
    }
    if (solid.face_normal_m) {
      entries.push(["Normal (m)", formatVec3(solid.face_normal_m)]);
    }
  }

  const relatedNames = relatedParameterIds(summary.selection, summary)
    .map((id) => parameterRows.find((row) => row.id === id)?.name)
    .filter(Boolean);
  if (relatedNames.length) {
    entries.push(["Related params", relatedNames.join(", ")]);
  }

  renderInfo(selectionInfo, entries);
}

function clearSelection() {
  selectedBinding = null;
  selectedFrame = null;
  document.getElementById("selection-edit").hidden = true;
  renderInfo(selectionInfo, [["Kind", "none"]]);
  renderHighlight([]);
  clearParameterFocus();
}

function renderHighlight(segments) {
  highlightOverlay.replaceChildren();
  for (const segment of segments) {
    const line = document.createElementNS("http://www.w3.org/2000/svg", "line");
    line.setAttribute("x1", String(segment.start_px[0]));
    line.setAttribute("y1", String(segment.start_px[1]));
    line.setAttribute("x2", String(segment.end_px[0]));
    line.setAttribute("y2", String(segment.end_px[1]));
    highlightOverlay.append(line);
  }
}

function handlePickSummary(summary, sourceLabel) {
  cancelFeatureReview();
  selectedBinding = null;
  selectedFrame = null;
  const frame = summary.selection_frame;
  const matchesPreview = sourceLabel !== "preview" || (frame?.source_revision === previewSelectionFrame?.source_revision && frame?.scene_revision === previewSelectionFrame?.scene_revision);
  const currentSource = frame?.source_revision === featureTree?.revision;
  if (summary.selection_binding && matchesPreview && currentSource) {
    selectedBinding = summary.selection_binding;
    selectedFrame = frame;
  }
  renderSelectedDimensionForm();
  renderSelection(summary);
  renderHighlight(summary.highlight_segments_px ?? []);
  if (summary.selection.kind === "none") {
    setStatus(
      sourceLabel === "preview"
        ? "No geometry at click point."
        : "No geometry picked in 3D viewport.",
    );
    return;
  }
  const refId = summary.selection.inferred_topo_ref_id;
  if (refId && currentPath) {
    showReferenceIntent(refId).catch((error) => setStatus(`Error: ${error}`));
  }
  const label = summary.selection.kind.replaceAll("_", " ");
  // Related parameter/name guesses remain display hints; selecting geometry
  // does not focus an editable parameter or create an inferred mutation.
  const relatedNames = [];
  let message =
    sourceLabel === "preview" ? `Selected ${label}` : `3D viewport: ${label}`;
  if (relatedNames.length) {
    message += ` — related: ${relatedNames.join(", ")}`;
  }
  if (!selectedBinding) message += " — no current unique editable source binding; refresh or select supported geometry.";
  setStatus(message);
}

async function pickAtPreview(event) {
  if (!currentPath || documentMutationBusy) {
    return;
  }
  const path = currentPath;
  const sequence = documentLoadSequence;
  const coords = previewImageCoords(event);
  if (!coords) {
    return;
  }

  setStatus(`Picking at ${coords.x.toFixed(0)}, ${coords.y.toFixed(0)}…`);
  try {
    const summary = await invoke("pick_document_cmd", {
      path,
      x: coords.x,
      y: coords.y,
    });
    if (sequence !== documentLoadSequence || currentPath !== path || documentMutationBusy) return;
    handlePickSummary(summary, "preview");
  } catch (error) {
    setStatus(`Error: ${error}`);
  }
}

let previewSyncTimer = null;

function clearPreviewSyncing() {
  if (previewSyncTimer) {
    clearTimeout(previewSyncTimer);
    previewSyncTimer = null;
  }
  previewFrame.classList.remove("camera-syncing", "camera-synced");
  previewSyncBadge.hidden = true;
}

function showPreviewSyncing() {
  if (previewSyncTimer) {
    clearTimeout(previewSyncTimer);
    previewSyncTimer = null;
  }
  previewFrame.classList.remove("camera-synced");
  previewFrame.classList.add("camera-syncing");
  previewSyncBadge.textContent = "syncing";
  previewSyncBadge.hidden = false;
}

function flashPreviewSync() {
  previewFrame.classList.remove("camera-syncing");
  previewFrame.classList.add("camera-synced");
  previewSyncBadge.textContent = "camera";
  previewSyncBadge.hidden = false;
  if (previewSyncTimer) {
    clearTimeout(previewSyncTimer);
  }
  previewSyncTimer = setTimeout(() => {
    previewFrame.classList.remove("camera-synced");
    previewSyncBadge.hidden = true;
    previewSyncTimer = null;
  }, 450);
}

function formatValueMm(valueMm) {
  if (valueMm == null) {
    return "—";
  }
  return `${valueMm.toFixed(2)} mm`;
}

function formatAngleRad(valueDeg) {
  const radians = (valueDeg * Math.PI) / 180;
  const piMultiple = radians / Math.PI;
  if (Math.abs(piMultiple - 1) < 0.01) {
    return "π rad";
  }
  if (Math.abs(piMultiple - 2) < 0.01) {
    return "2π rad";
  }
  if (Math.abs(piMultiple - 0.5) < 0.01) {
    return "π/2 rad";
  }
  return `${radians.toFixed(2)} rad`;
}

function formatParameterValue(row) {
  if (row.value_deg != null) {
    return `${row.value_deg.toFixed(1)}° (${formatAngleRad(row.value_deg)})`;
  }
  return formatValueMm(row.value_mm);
}

function updateUndoRedoButtons() {
  undoBtn.disabled = !documentHistoryState?.can_undo;
  redoBtn.disabled = !documentHistoryState?.can_redo;
}

function resetDocumentHistory() {
  documentHistoryState = null;
  updateUndoRedoButtons();
}

function acceptDocumentHistory(state) {
  documentHistoryState = state;
  updateUndoRedoButtons();
}

async function applyParameterChange(id, expr) {
  if (documentMutationBusy) throw new Error("Another document edit is in progress.");
  documentMutationBusy = true;
  cancelFeatureReview();
  const path = currentPath;
  try {
    const state = await invoke("set_document_parameter_cmd", { path, id, expr, history: documentHistoryState?.history ?? null });
    acceptDocumentHistory(state);
    await loadDocument(path, { keepParamHistory: true });
  } finally { documentMutationBusy = false; }
}

async function applyParameter(row, input) {
  const nextExpr = input.value.trim();
  if (!nextExpr || nextExpr === row.expr) {
    input.value = row.expr;
    return;
  }

  setStatus(`Updating ${row.name}…`);
  try {
    await applyParameterChange(row.id, nextExpr);
    setStatus(`Updated ${row.name}`);
  } catch (error) {
    input.value = row.expr;
    setStatus(`Error: ${error}`);
  }
}

async function undoParameterChange() {
  if (documentMutationBusy || !currentPath || !documentHistoryState?.can_undo) {
    return;
  }

  documentMutationBusy = true;
  cancelFeatureReview();
  setStatus("Undoing…");
  try {
    const state = await invoke("undo_document_cmd", {
      path: currentPath,
      history: documentHistoryState.history,
    });
    acceptDocumentHistory(state);
    await loadDocument(currentPath, { keepParamHistory: true });
    setStatus("Undid document edit");
  } catch (error) {
    setStatus(`Error: ${error}`);
  } finally { documentMutationBusy = false; }
}

async function redoParameterChange() {
  if (documentMutationBusy || !currentPath || !documentHistoryState?.can_redo) {
    return;
  }

  documentMutationBusy = true;
  cancelFeatureReview();
  setStatus("Redoing…");
  try {
    const state = await invoke("redo_document_cmd", {
      path: currentPath,
      history: documentHistoryState.history,
    });
    acceptDocumentHistory(state);
    await loadDocument(currentPath, { keepParamHistory: true });
    setStatus("Redid document edit");
  } catch (error) {
    setStatus(`Error: ${error}`);
  } finally { documentMutationBusy = false; }
}

function renderParameters(rows) {
  parameterRows = rows;
  parametersPanel.replaceChildren();

  if (!rows.length) {
    const empty = document.createElement("p");
    empty.className = "parameters-empty";
    empty.textContent = "No parameters.";
    parametersPanel.append(empty);
    return;
  }

  for (const row of rows) {
    const wrapper = document.createElement("div");
    wrapper.className = "param-row";

    const label = document.createElement("label");
    label.textContent = row.name;
    label.htmlFor = `param-${row.id}`;

    const input = document.createElement("input");
    input.id = `param-${row.id}`;
    input.type = "text";
    input.value = row.expr;
    input.placeholder = row.expr_hint ?? "";
    input.title = row.unit_hint ?? "";
    input.spellcheck = false;
    input.addEventListener("keydown", (event) => {
      if (event.key === "Enter") {
        event.preventDefault();
        input.blur();
      }
    });
    input.addEventListener("blur", () => {
      applyParameter(row, input).catch((error) => setStatus(`Error: ${error}`));
    });

    const value = document.createElement("span");
    value.className = "param-value";
    value.textContent = formatParameterValue(row);

    const intentBtn = document.createElement("button");
    intentBtn.type = "button";
    intentBtn.className = "param-intent";
    intentBtn.textContent = "Intent";
    intentBtn.title = `What drives ${row.name} and what an edit to it changes`;
    intentBtn.addEventListener("click", () => {
      showParameterIntent(row).catch((error) => setStatus(`Error: ${error}`));
    });

    const head = document.createElement("div");
    head.className = "param-head";
    head.append(label, intentBtn);

    wrapper.append(head, input, value);
    if (row.unit_hint) {
      const hint = document.createElement("span");
      hint.className = "param-hint";
      hint.textContent = row.unit_hint;
      wrapper.append(hint);
    }
    parametersPanel.append(wrapper);
  }
}

// Show backend warnings as they are; the UI decides nothing about them.
function renderWarnings(warnings) {
  warningsPanel.replaceChildren();
  for (const warning of warnings) {
    const item = document.createElement("li");
    item.textContent = `Warning: ${warning.message}`;
    warningsPanel.append(item);
  }
  warningsPanel.hidden = warnings.length === 0;
}

async function loadParameters() {
  if (!currentPath) {
    renderParameters([]);
    return;
  }
  const rows = await invoke("list_document_parameters_cmd", { path: currentPath });
  renderParameters(rows);
}

async function loadTemplates() {
  const templates = await invoke("list_templates");
  templateSelect.replaceChildren();
  for (const template of templates) {
    const option = document.createElement("option");
    option.value = template.id;
    option.textContent = template.label;
    templateSelect.append(option);
  }
}

async function loadDocument(path, options = {}) {
  if (documentMutationBusy && !options.keepParamHistory) return;
  if (!path) {
    setStatus("No document selected.");
    return;
  }

  const loadSequence = ++documentLoadSequence;
  renderSketchCreation(null);
  holeControls.render(null);
  revolveControls.render(null);
  filletControls.render(null);
  chamferControls.render(null);
  shellControls.render(null);
  patternControls.render(null);
  loftControls.render(null);
  planeControls.render(null);
  sweepControls.render(null);
  libraryControls.render(null);
  versionControls.render(null);
  conditionControls.render(null);
  proposalControls.render(null);
  renderWarnings([]);
  cancelFeatureReview();
  clearSketchDraft();
  currentPath = path;
  if (!options.keepParamHistory) {
    resetDocumentHistory();
  }
  setStatus(`Loading ${path}…`);

  // A document that no longer regenerates has no preview, but its info,
  // parameters, and regeneration inspection still load so it can be repaired.
  const [inspectResult, previewResult, regenerationResult, parametersResult, featuresResult, sketchesResult, sketchCreationResult, formsResult, planesResult, librariesResult, warningsResult, versionsResult] =
    await Promise.allSettled([
      invoke("inspect_document_cmd", { path }),
      invoke("preview_document_cmd", { path }),
      invoke("inspect_regeneration_cmd", { path }),
      options.skipParameters
        ? Promise.resolve(null)
        : invoke("list_document_parameters_cmd", { path }),
      invoke("list_document_features_cmd", { path }),
      invoke("inspect_sketches_cmd", { path }),
      invoke("inspect_sketch_creation_cmd", { path }),
      invoke("inspect_creation_forms_cmd", { path }),
      invoke("inspect_plane_creation_cmd", { path }),
      invoke("inspect_libraries_cmd", { path }),
      invoke("list_document_warnings_cmd", { path }),
      invoke("list_document_versions_cmd", { path }),
    ]);
  if (loadSequence !== documentLoadSequence || currentPath !== path) return;
  renderSketchEditor(sketchesResult.status === "fulfilled" ? sketchesResult.value : null);
  renderFeatureTree(featuresResult.status === "fulfilled" ? featuresResult.value : null);
  if (inspectResult.status === "rejected") {
    throw inspectResult.reason;
  }
  const inspect = inspectResult.value;
  const forms = formsResult.status === "fulfilled" ? formsResult.value : {};
  const form = state => state?.document_id === inspect.id ? state : null;
  holeControls.render(form(forms.hole));
  revolveControls.render(form(forms.revolve));
  filletControls.render(form(forms.fillet));
  chamferControls.render(form(forms.chamfer));
  shellControls.render(form(forms.shell));
  patternControls.render(form(forms.pattern));
  loftControls.render(form(forms.loft));
  planeControls.render(planesResult.status === "fulfilled" && planesResult.value.document_id === inspect.id ? planesResult.value : null);
  sweepControls.render(form(forms.sweep));
  renderSketchCreation(sketchCreationResult.status === "fulfilled" && sketchCreationResult.value.document_id === inspect.id ? sketchCreationResult.value : null);
  // Part and drawing documents are refused by the backend, which hides the panel.
  const inspected = regenerationResult.status === "fulfilled" ? regenerationResult.value : null;
  proposalControls.render(featureTree ? {document_id: inspect.id, revision: featureTree.revision} : null);
  conditionControls.render(inspected && featureTree ? {
    document_id: inspect.id, revision: featureTree.revision, conditions: inspected.conditions ?? [],
    parameters: (parametersResult.value ?? parameterRows).filter(row => row.value_deg == null).map(row => row.name),
  } : null);
  versionControls.render(versionsResult.status === "fulfilled" ? versionsResult.value : null);
  libraryControls.render(librariesResult.status === "fulfilled" ? librariesResult.value : null, path, loadSequence);

  renderInfo(docInfo, [
    ["Name", inspect.name],
    ["ID", inspect.id],
    ["Path", path],
    ["Sketches", inspect.sketches],
    ["Features", inspect.features],
    ["Parameters", inspect.parameters],
    ["Topo refs", inspect.semantic_refs],
  ]);

  if (regenerationResult.status === "fulfilled") {
    renderRegeneration(regenerationResult.value);
  } else {
    renderRegenerationUnavailable(regenerationResult.reason);
  }

  if (parametersResult.status === "fulfilled" && parametersResult.value) {
    renderParameters(parametersResult.value);
  } else if (parametersResult.status === "rejected") {
    renderParameters([]);
  }

  renderWarnings([
    ...(warningsResult.status === "fulfilled" ? warningsResult.value : []),
    ...(regenerationResult.status === "fulfilled" ? regenerationResult.value.warnings ?? [] : []),
    // Those of the parts of an assembly.
    ...(previewResult.status === "fulfilled" ? previewResult.value.warnings ?? [] : []),
  ]);

  clearSelection();
  clearIntent();

  if (previewResult.status === "rejected") {
    previewSelectionFrame = null;
    preview.removeAttribute("src");
    preview.alt = "No preview";
    const gap = previewGap(
      regenerationResult.status === "fulfilled" ? regenerationResult.value : null,
      previewResult.reason,
    );
    renderPreviewGap(gap);
    renderInfo(previewInfo, [["Preview", gap.failed ? "unavailable" : "no solid body yet"]]);
    setStatus(
      gap.failed
        ? `Loaded ${inspect.name} without a preview: ${previewResult.reason}`
        : `Loaded ${inspect.name}. ${gap.title}.`,
    );
    return;
  }
  const previewData = previewResult.value;
  previewSelectionFrame = previewData.selection_frame ?? null;
  preview.src = `data:image/png;base64,${previewData.png_base64}`;
  preview.alt = previewData.name;
  renderPreviewGap(null);

  renderInfo(previewInfo, [
    ["Triangles", previewData.triangles],
    ["Vertices", previewData.vertices],
    [
      "Bounds min (m)",
      previewData.bounds_min_m.map((v) => v.toFixed(4)).join(", "),
    ],
    [
      "Bounds max (m)",
      previewData.bounds_max_m.map((v) => v.toFixed(4)).join(", "),
    ],
  ]);

  setStatus(`Loaded ${previewData.name}`);
}

async function openDocument() {
  const selected = await open({
    directory: true,
    multiple: false,
    title: "Open .ocad.d directory",
  });
  if (selected) {
    await loadDocument(selected);
  }
}

async function openViewport() {
  if (!currentPath) {
    setStatus("Open a document first.");
    return;
  }
  setStatus("Opening 3D viewport…");
  await invoke("open_viewport_cmd", { path: currentPath });
  setStatus("3D viewport open — click geometry to update Selection.");
}

async function listenViewportPicks() {
  await listen("viewport-pick", (event) => {
    handlePickSummary(event.payload, "viewport");
  });
}

async function listenPreviewSync() {
  await listen("preview-syncing", () => {
    showPreviewSyncing();
  });
  await listen("preview-synced", (event) => {
    const synced = event.payload;
    preview.src = `data:image/png;base64,${synced.png_base64}`;
    renderHighlight(synced.highlight_segments_px ?? []);
    flashPreviewSync();
  });
  await listen("preview-sync-failed", () => {
    clearPreviewSyncing();
  });
}

async function createSample() {
  const selected = await save({
    title: "Create sample document",
    defaultPath: "sample.ocad.d",
  });
  if (!selected) {
    return;
  }
  const templateId = templateSelect.value;
  await invoke("create_template_document", {
    path: selected,
    templateId,
  });
  await loadDocument(selected);
}

highlightOverlay.setAttribute("viewBox", `0 0 ${PREVIEW_WIDTH} ${PREVIEW_HEIGHT}`);

async function boot() {
  try {
    await listenViewportPicks();
    await listenPreviewSync();
    await loadTemplates();
    const defaultPath = await invoke("default_example_path");
    if (defaultPath) {
      await loadDocument(defaultPath);
    } else {
      setStatus("Open a .ocad.d directory to preview.");
      renderParameters([]);
      clearSelection();
      resetDocumentHistory();
    }
  } catch (error) {
    setStatus(`Error: ${error}`);
  }
}

openBtn.addEventListener("click", () => {
  openDocument().catch((error) => setStatus(`Error: ${error}`));
});

preview.addEventListener("click", (event) => {
  pickAtPreview(event).catch((error) => setStatus(`Error: ${error}`));
});

refreshBtn.addEventListener("click", () => {
  loadDocument(currentPath, { keepParamHistory: true }).catch((error) =>
    setStatus(`Error: ${error}`),
  );
});

undoBtn.addEventListener("click", () => {
  undoParameterChange().catch((error) => setStatus(`Error: ${error}`));
});

redoBtn.addEventListener("click", () => {
  redoParameterChange().catch((error) => setStatus(`Error: ${error}`));
});

document.addEventListener("keydown", (event) => {
  if (!(event.ctrlKey || event.metaKey)) {
    return;
  }
  const key = event.key.toLowerCase();
  if (key === "z" && !event.shiftKey) {
    event.preventDefault();
    undoParameterChange().catch((error) => setStatus(`Error: ${error}`));
    return;
  }
  if ((key === "z" && event.shiftKey) || key === "y") {
    event.preventDefault();
    redoParameterChange().catch((error) => setStatus(`Error: ${error}`));
  }
});

viewportBtn.addEventListener("click", () => {
  openViewport().catch((error) => setStatus(`Error: ${error}`));
});

createBtn.addEventListener("click", () => {
  createSample().catch((error) => setStatus(`Error: ${error}`));
});

boot();

function cancelFeatureReview() {
  holeControls.cancel();
  revolveControls.cancel();
  filletControls.cancel();
  chamferControls.cancel();
  shellControls.cancel();
  patternControls.cancel();
  loftControls.cancel();
  planeControls.cancel();
  sweepControls.cancel();
  libraryControls.cancel();
  cancelSketchCreationReview();
  featureReviewSequence += 1;
  reviewedFeatureEdit = null;
  document.getElementById("feature-review").hidden = true;
}

function extrudeResult({ edit, combination }) {
  if (!combination) return "new body";
  const cubic = value => `${(value * 1e9).toFixed(3)} mm³`;
  return `${edit.mode === "cut" ? "cut from" : "join to"} ${combination.target_name}: ${edit.mode === "cut" ? "removes" : "adds"} ${cubic(combination.changed_volume_m3)}`;
}

const extentText = extent => `${extent.through_all ? "through all" : `length ${extent.length_expr}`}${extent.reversed ? ", reversed" : extent.symmetric ? " to each side" : extent.back_length_expr ? ` and ${extent.back_length_expr} the other way` : ""}`;

/// Fields of a `set_extent` edit (ADR-147). The backend checks how they combine.
function extentControls(row) {
  const panel = document.createElement("details"); panel.className = "extent-row";
  const summary = document.createElement("summary"); summary.textContent = `${row.feature_type === "extrude" ? "Direction and extent" : "Depth and extent"}: ${extentText(row.extent)}`;
  const direction = document.getElementById("feature-direction").cloneNode(true); direction.removeAttribute("id");
  direction.value = row.extent.reversed ? "reversed" : row.extent.symmetric ? "symmetric" : row.extent.back_length_expr ? "two_sided" : "";
  const hole = row.feature_type !== "extrude";
  // A hole runs one way, or the same length to both sides (ADR-148).
  if (hole) direction.querySelectorAll('[value="reversed"],[value="two_sided"]').forEach(option => option.remove());
  const input = (value, name) => { const element = document.createElement("input"); element.value = value; element.dataset.extent = name; return element; };
  const through = input("", "through_all"); through.type = "checkbox"; through.checked = Boolean(row.extent.through_all);
  const length = input(row.extent.length_expr || "8 mm", "length_expr");
  const back = input(row.extent.back_length_expr || "4 mm", "back_length_expr");
  const label = (text, element) => { const wrapper = document.createElement("label"); wrapper.append(text, element); return wrapper; };
  const backLabel = label("Length the other way ", back);
  const button = document.createElement("button"); button.type = "button"; button.textContent = "Review direction";
  const show = () => { length.disabled = through.checked; backLabel.hidden = direction.value !== "two_sided"; };
  panel.addEventListener("input", () => { cancelFeatureReview(); show(); });
  button.addEventListener("click", () => {
    const extent = through.checked ? { through_all: true } : { length_expr: length.value.trim() };
    if (direction.value === "two_sided") extent.back_length_expr = back.value.trim();
    else if (direction.value) extent[direction.value] = true;
    reviewFeatureEdit({ operation: "set_extent", id: row.id, extent });
  });
  panel.append(summary, label("Direction ", direction), label(hole ? "Through all " : "Through all, for a cut ", through), label("Length ", length), backLabel, button);
  show();
  return panel;
}

async function reviewFeatureEdit(edit, selectionEdit = null) {
  if (featureBusy || documentMutationBusy || !featureTree || !currentPath) return;
  cancelFeatureReview();
  clearSketchDraft(); drawSketch();
  featureBusy = true;
  const path = currentPath;
  const reviewSequence = featureReviewSequence;
  const revision = featureTree.revision;
  const sequence = documentLoadSequence;
  setStatus("Verifying feature edit…");
  try {
    const plan = selectionEdit
      ? await invoke("plan_selection_edit_cmd", { path, edit: selectionEdit })
      : await invoke("plan_feature_edit_cmd", { path, revision, edit });
    if (reviewSequence !== featureReviewSequence || sequence !== documentLoadSequence || path !== currentPath || revision !== featureTree?.revision) return;
    reviewedFeatureEdit = { path, revision, edit: plan.edit, selectionEdit };
    const volume = plan.evidence.volume_m3;
    const admitted = plan.edit;
    const detail = admitted.operation === "set_expression" ? `${admitted.field} = ${admitted.expr}`
      : admitted.operation === "create_extrude" ? `${admitted.sketch_feature} / ${admitted.profile_ref}, ${extentText(admitted)}, ${extrudeResult(plan)}`
      : admitted.operation === "set_count" ? `${admitted.count} copies, the original included`
      : admitted.operation === "set_extent" ? extentText(admitted.extent)
      : admitted.operation === "move" ? `position ${Object.entries(admitted.position).map(([key, value]) => `${key} ${value}`).join(" ")}`
      : admitted.suppressed ? "suppress" : "enable";

    document.getElementById("feature-effect").textContent = `${admitted.id}: ${detail}. Result: ${plan.evidence.no_op ? "no source change" : volume == null ? "no solid body" : `${(volume * 1e9).toFixed(3)} mm³`}. ${plan.evidence.no_op ? "No regeneration needed." : "Geometry, display mesh and required assertions verified."} Source changes only when Apply is pressed.`;
    document.getElementById("feature-review").hidden = false;
    setStatus("Edit verified. Review the result and apply.");
  } catch (error) {
    if (reviewSequence === featureReviewSequence && sequence === documentLoadSequence && path === currentPath) setStatus(`Edit refused: ${error}`);
  }
  finally { featureBusy = false; }
}

let suggestedExtrudeId = document.getElementById("feature-id").value;

function renderFeatureTree(tree) {
  featureTree = tree;
  cancelFeatureReview();
  const panel = document.getElementById("feature-tree");
  const profiles = document.getElementById("feature-profile");
  panel.replaceChildren(); profiles.replaceChildren();
  document.getElementById("feature-create-review").disabled = !tree;
  if (!tree) { panel.textContent = "Feature editing requires a part document."; return; }
  const newId = document.getElementById("feature-id");
  // Keep a typed ID until a feature uses it.
  if (newId.value === suggestedExtrudeId || tree.rows.some(row => row.id === newId.value)) newId.value = tree.suggested_extrude_id;
  suggestedExtrudeId = tree.suggested_extrude_id;
  tree.rows.forEach((row, index) => {
    const wrapper = document.createElement("div"); wrapper.className = "feature-row"; wrapper.dataset.featureId = row.id;
    const title = document.createElement("strong");
    title.textContent = `${row.name} (${row.feature_type})${row.suppressed ? " — suppressed" : ""}`;
    const identity = document.createElement("small"); identity.textContent = row.id;
    wrapper.append(title, identity);
    for (const field of row.fields) {
      const label = document.createElement("label"); label.textContent = `${field.field} — ${field.unit_hint}`;
      const input = document.createElement("input"); input.value = field.expr; input.dataset.field = field.field;
      input.addEventListener("input", cancelFeatureReview);
      const button = document.createElement("button"); button.type = "button"; button.textContent = "Review dimension";
      button.addEventListener("click", () => reviewFeatureEdit({ operation: "set_expression", id: row.id, field: field.field, expr: input.value.trim() }));
      label.append(input); wrapper.append(label, button);
    }
    if (row.extent) wrapper.append(extentControls(row));
    if (row.count != null) {
      const label = document.createElement("label"); label.textContent = "Number of copies, the original included";
      const input = document.createElement("input"); input.type = "number"; input.min = 2; input.max = 64; input.step = 1; input.value = row.count; input.dataset.count = "";
      input.addEventListener("input", cancelFeatureReview);
      const button = document.createElement("button"); button.type = "button"; button.textContent = "Review count";
      button.addEventListener("click", () => {
        const count = Number(input.value);
        if (!Number.isInteger(count) || count < 0) { cancelFeatureReview(); setStatus("Edit refused: enter a whole number of copies"); return; }
        reviewFeatureEdit({ operation: "set_count", id: row.id, count });
      });
      label.append(input); wrapper.append(label, button);
    }
    const action = (text, edit, disabled = false) => {
      const button = document.createElement("button"); button.type = "button"; button.textContent = text; button.disabled = disabled;
      button.addEventListener("click", () => reviewFeatureEdit(edit)); wrapper.append(button);
    };
    action(row.suppressed ? "Review enable" : "Review suppress", { operation: "suppress", id: row.id, suppressed: !row.suppressed });
    action("Review move up", { operation: "move", id: row.id, position: { before: tree.rows[index - 1]?.id } }, index === 0);
    action("Review move down", { operation: "move", id: row.id, position: { after: tree.rows[index + 1]?.id } }, index === tree.rows.length - 1);
    panel.append(wrapper);
    row.closed_profiles.forEach(profile => {
      const option = document.createElement("option"); option.value = JSON.stringify({ sketch_feature: row.id, profile_ref: profile });
      option.textContent = `${row.name}: ${profile}`; profiles.append(option);
    });
  });
  document.getElementById("feature-create-review").disabled = profiles.options.length === 0;
}

document.getElementById("feature-create").addEventListener("input", cancelFeatureReview);
document.getElementById("feature-mode").addEventListener("input", event => { document.getElementById("feature-length").disabled = event.target.value === "cut_through"; });
document.getElementById("feature-direction").addEventListener("input", event => { document.getElementById("feature-back-length-label").hidden = event.target.value !== "two_sided"; });
document.getElementById("feature-create").addEventListener("submit", event => {
  event.preventDefault();
  const profile = document.getElementById("feature-profile").value;
  if (!profile) return;
  const mode = document.getElementById("feature-mode").value;
  const extent = mode === "cut_through" ? { mode: "cut", through_all: true } : { mode, length_expr: document.getElementById("feature-length").value.trim() };
  const direction = document.getElementById("feature-direction").value;
  if (direction === "two_sided") extent.back_length_expr = document.getElementById("feature-back-length").value.trim();
  else if (direction) extent[direction] = true;
  reviewFeatureEdit({ operation: "create_extrude", ...JSON.parse(profile), id: document.getElementById("feature-id").value.trim(), name: document.getElementById("feature-name").value.trim(), ...extent });
});
document.getElementById("feature-cancel").addEventListener("click", cancelFeatureReview);
document.getElementById("feature-apply").addEventListener("click", async () => {
  if (featureBusy || documentMutationBusy || !reviewedFeatureEdit) return;
  const reviewed = reviewedFeatureEdit;
  if (reviewed.path !== currentPath || reviewed.revision !== featureTree?.revision) { cancelFeatureReview(); return; }
  featureBusy = true;
  documentMutationBusy = true;
  try {
    const result = reviewed.selectionEdit
      ? await invoke("apply_selection_edit_cmd", { path: reviewed.path, edit: reviewed.selectionEdit, history: documentHistoryState?.history ?? null })
      : await invoke("apply_feature_edit_cmd", { path: reviewed.path, revision: reviewed.revision, edit: reviewed.edit, history: documentHistoryState?.history ?? null });
    if (currentPath === reviewed.path) {
      acceptDocumentHistory(result.history);
      await loadDocument(currentPath, { keepParamHistory: true });
      setStatus("Applied verified feature edit.");
    }
  } catch (error) { setStatus(`Edit refused: ${error}`); }
  finally { featureBusy = false; documentMutationBusy = false; cancelFeatureReview(); }
});

function renderSelectedDimensionForm() {
  const form = document.getElementById("selection-edit");
  form.hidden = !selectedBinding;
  if (!selectedBinding) return;
  document.getElementById("selection-source").textContent = `Source: ${selectedBinding.target.kind} → ${selectedBinding.feature_id}`;
  const fields = document.getElementById("selection-field"); fields.replaceChildren();
  selectedBinding.fields.forEach(field => {
    const option = document.createElement("option"); option.value = field.field; option.textContent = `${field.field} (${field.unit_hint})`; fields.append(option);
  });
  updateSelectedDimensionExpression();
}
function updateSelectedDimensionExpression() {
  cancelFeatureReview();
  const field = selectedBinding?.fields.find(f => f.field === document.getElementById("selection-field").value);
  document.getElementById("selection-expr").value = field?.expr ?? "";
}
document.getElementById("selection-field").addEventListener("change", updateSelectedDimensionExpression);
document.getElementById("selection-expr").addEventListener("input", cancelFeatureReview);
document.getElementById("selection-edit").addEventListener("submit", event => {
  event.preventDefault();
  if (!selectedBinding || !selectedFrame) return;
  const edit = { source_revision: selectedFrame.source_revision, scene_revision: selectedFrame.scene_revision, target: selectedBinding.target, field: document.getElementById("selection-field").value, expr: document.getElementById("selection-expr").value.trim() };
  reviewFeatureEdit(null, edit);
});

const holeControls = createHoleControls({
  invoke, context: () => ({path: currentPath, revision: featureTree?.revision, loadSequence: documentLoadSequence,
    busy: documentMutationBusy || featureBusy || sketchBusy || sketchCreateBusy, history: documentHistoryState?.history ?? null}),
  clearOtherDrafts: () => { cancelFeatureReview(); clearSketchDraft(); drawSketch(); },
  acceptHistory: acceptDocumentHistory, reload: loadDocument,
  setBusy: value => { documentMutationBusy = value; }, setStatus,
});

const revolveControls = createRevolveControls({
  invoke, context: () => ({path: currentPath, revision: featureTree?.revision, loadSequence: documentLoadSequence,
    busy: documentMutationBusy || featureBusy || sketchBusy || sketchCreateBusy || holeControls.busy(), history: documentHistoryState?.history ?? null}),
  clearOtherDrafts: () => { cancelFeatureReview(); clearSketchDraft(); drawSketch(); },
  acceptHistory: acceptDocumentHistory, reload: loadDocument,
  setBusy: value => { documentMutationBusy = value; }, setStatus,
});

const filletControls = createEdgeControls({
  kind: "fillet", size: "radius",
  plan: args => invoke("plan_fillet_create_cmd", args), apply: args => invoke("apply_fillet_create_cmd", args),
  context: () => ({path: currentPath, revision: featureTree?.revision, loadSequence: documentLoadSequence,
    busy: documentMutationBusy || featureBusy || sketchBusy || sketchCreateBusy || holeControls.busy() || revolveControls.busy(), history: documentHistoryState?.history ?? null}),
  clearOtherDrafts: () => { cancelFeatureReview(); clearSketchDraft(); drawSketch(); },
  acceptHistory: acceptDocumentHistory, reload: loadDocument,
  setBusy: value => { documentMutationBusy = value; }, setStatus,
});

const chamferControls = createEdgeControls({
  kind: "chamfer", size: "distance",
  plan: args => invoke("plan_chamfer_create_cmd", args), apply: args => invoke("apply_chamfer_create_cmd", args),
  context: () => ({path: currentPath, revision: featureTree?.revision, loadSequence: documentLoadSequence,
    busy: documentMutationBusy || featureBusy || sketchBusy || sketchCreateBusy || holeControls.busy() || revolveControls.busy() || filletControls.busy(), history: documentHistoryState?.history ?? null}),
  clearOtherDrafts: () => { cancelFeatureReview(); clearSketchDraft(); drawSketch(); },
  acceptHistory: acceptDocumentHistory, reload: loadDocument,
  setBusy: value => { documentMutationBusy = value; }, setStatus,
});

const conditionControls = createConditionControls({
  plan: args => invoke("plan_condition_edit_cmd", args), apply: args => invoke("apply_condition_edit_cmd", args),
  context: () => ({path: currentPath, revision: featureTree?.revision, loadSequence: documentLoadSequence,
    busy: documentMutationBusy || featureBusy || sketchBusy || sketchCreateBusy, history: documentHistoryState?.history ?? null}),
  clearOtherDrafts: () => { cancelFeatureReview(); clearSketchDraft(); drawSketch(); },
  acceptHistory: acceptDocumentHistory, reload: loadDocument,
  setBusy: value => { documentMutationBusy = value; }, setStatus,
});

const proposalControls = createProposalControls({
  review: args => invoke("review_proposal_cmd", args), apply: args => invoke("apply_proposal_cmd", args),
  chooseFile: () => open({multiple: false, filters: [{name: "Proposal (DesignPatch JSON)", extensions: ["json"]}]}),
  context: () => ({path: currentPath, revision: featureTree?.revision, loadSequence: documentLoadSequence,
    busy: documentMutationBusy || featureBusy || sketchBusy || sketchCreateBusy, history: documentHistoryState?.history ?? null}),
  clearOtherDrafts: () => { cancelFeatureReview(); clearSketchDraft(); drawSketch(); },
  acceptHistory: acceptDocumentHistory, reload: loadDocument,
  setBusy: value => { documentMutationBusy = value; }, setStatus,
});

const versionControls = createVersionControls({
  compare: args => invoke("compare_document_version_cmd", args),
  context: () => ({path: currentPath, loadSequence: documentLoadSequence, busy: documentMutationBusy}), setStatus,
});

const shellControls = createShellControls({
  plan: args => invoke("plan_shell_create_cmd", args), apply: args => invoke("apply_shell_create_cmd", args),
  context: () => ({path: currentPath, revision: featureTree?.revision, loadSequence: documentLoadSequence,
    busy: documentMutationBusy || featureBusy || sketchBusy || sketchCreateBusy || holeControls.busy() || revolveControls.busy() || filletControls.busy() || chamferControls.busy(), history: documentHistoryState?.history ?? null}),
  clearOtherDrafts: () => { cancelFeatureReview(); clearSketchDraft(); drawSketch(); },
  acceptHistory: acceptDocumentHistory, reload: loadDocument,
  setBusy: value => { documentMutationBusy = value; }, setStatus,
});

const patternControls = createPatternControls({
  plan: args => invoke("plan_pattern_create_cmd", args), apply: args => invoke("apply_pattern_create_cmd", args),
  context: () => ({path: currentPath, revision: featureTree?.revision, loadSequence: documentLoadSequence,
    busy: documentMutationBusy || featureBusy || sketchBusy || sketchCreateBusy || holeControls.busy() || revolveControls.busy() || filletControls.busy() || chamferControls.busy() || shellControls.busy(), history: documentHistoryState?.history ?? null}),
  clearOtherDrafts: () => { cancelFeatureReview(); clearSketchDraft(); drawSketch(); },
  acceptHistory: acceptDocumentHistory, reload: loadDocument,
  setBusy: value => { documentMutationBusy = value; }, setStatus,
});

const loftControls = createLoftControls({
  plan: args => invoke("plan_loft_create_cmd", args), apply: args => invoke("apply_loft_create_cmd", args),
  context: () => ({path: currentPath, revision: featureTree?.revision, loadSequence: documentLoadSequence,
    busy: documentMutationBusy || featureBusy || sketchBusy || sketchCreateBusy || holeControls.busy() || revolveControls.busy() || filletControls.busy() || chamferControls.busy() || shellControls.busy() || patternControls.busy(), history: documentHistoryState?.history ?? null}),
  clearOtherDrafts: () => { cancelFeatureReview(); clearSketchDraft(); drawSketch(); },
  acceptHistory: acceptDocumentHistory, reload: loadDocument,
  setBusy: value => { documentMutationBusy = value; }, setStatus,
});

const planeControls = createPlaneControls({
  plan: args => invoke("plan_plane_create_cmd", args), apply: args => invoke("apply_plane_create_cmd", args),
  context: () => ({path: currentPath, revision: featureTree?.revision, loadSequence: documentLoadSequence,
    busy: documentMutationBusy || featureBusy || sketchBusy || sketchCreateBusy || holeControls.busy() || revolveControls.busy() || filletControls.busy() || chamferControls.busy() || shellControls.busy() || patternControls.busy() || loftControls.busy(), history: documentHistoryState?.history ?? null}),
  clearOtherDrafts: () => { cancelFeatureReview(); clearSketchDraft(); drawSketch(); },
  acceptHistory: acceptDocumentHistory, reload: loadDocument,
  setBusy: value => { documentMutationBusy = value; }, setStatus,
});

const sweepControls = createSweepControls({
  plan: args => invoke("plan_sweep_create_cmd", args), apply: args => invoke("apply_sweep_create_cmd", args),
  context: () => ({path: currentPath, revision: featureTree?.revision, loadSequence: documentLoadSequence,
    busy: documentMutationBusy || featureBusy || sketchBusy || sketchCreateBusy || holeControls.busy() || revolveControls.busy() || filletControls.busy() || chamferControls.busy() || shellControls.busy() || patternControls.busy() || loftControls.busy() || planeControls.busy(), history: documentHistoryState?.history ?? null}),
  clearOtherDrafts: () => { cancelFeatureReview(); clearSketchDraft(); drawSketch(); },
  acceptHistory: acceptDocumentHistory, reload: loadDocument,
  setBusy: value => { documentMutationBusy = value; }, setStatus,
});

const newPartControls = createNewPartControls({
  invoke, save, context: () => ({path: currentPath,
    busy: documentMutationBusy || featureBusy || sketchBusy || sketchCreateBusy || holeControls.busy() || revolveControls.busy() || filletControls.busy() || chamferControls.busy() || shellControls.busy() || patternControls.busy() || loftControls.busy() || planeControls.busy() || sweepControls.busy() || libraryControls.busy()}),
  load: loadDocument, setBusy: value => { documentMutationBusy = value; }, setStatus,
});

// ADR-114 Libraries panel: assembly documents only.
const libraryControls = createLibraryControls({
  invoke, context: () => ({path: currentPath, loadSequence: documentLoadSequence,
    busy: documentMutationBusy || featureBusy || sketchBusy || sketchCreateBusy || holeControls.busy() || revolveControls.busy() || filletControls.busy() || chamferControls.busy() || shellControls.busy() || patternControls.busy() || loftControls.busy() || planeControls.busy() || sweepControls.busy(), history: documentHistoryState?.history ?? null}),
  clearOtherDrafts: () => { cancelFeatureReview(); clearSketchDraft(); drawSketch(); },
  acceptHistory: acceptDocumentHistory, reload: loadDocument,
  setBusy: value => { documentMutationBusy = value; }, setStatus,
});

// Disposable sketch presentation/drafts. All source changes go to typed backend forms.
let sketchEditorState = null;
let sketchDraft = null;
let reviewedSketch = null;
let sketchReviewSequence = 0;
let sketchBusy = false;
let curveOptions = null;
// Disposable offset intent/review only. Source and generated IDs stay backend-owned.
const offsetControls = (() => {
  const control = id => document.getElementById("offset-" + id);
  let selected = [], reviewed = null;
  function clear(keepSelection) {
    reviewed = null; control("preview").hidden = true;
    if (!keepSelection) { selected = []; control("source").value = ""; }
  }
  function add(id) {
    if (sketchBusy || documentMutationBusy || !sketchRow()?.offset_targets.includes(id)) return;
    clearSketchDraft(true); document.getElementById("sketch-tool").value = "offset";
    if (!selected.includes(id)) selected.push(id);
    drawSketch();
  }
  function render(row) {
    const select = control("source"), old = select.value, ids = row?.offset_targets ?? [];
    select.replaceChildren(); const empty = document.createElement("option");
    empty.value = ""; empty.textContent = "Choose source curve"; select.append(empty);
    for (const id of ids) { const o = document.createElement("option"); o.value = id; o.textContent = id; select.append(o); }
    select.value = ids.includes(old) ? old : "";
    const list = control("curves"); list.replaceChildren();
    for (const [index, id] of selected.entries()) {
      const item = document.createElement("li"); item.dataset.offsetId = id;
      item.append(document.createTextNode(id + " "));
      for (const [label, delta] of [["Move up", -1], ["Move down", 1], ["Remove", 0]]) {
        const button = document.createElement("button"); button.type = "button"; button.textContent = label;
        button.setAttribute("aria-label", `${label} ${id}`);
        button.disabled = delta !== 0 && (index + delta < 0 || index + delta >= selected.length);
        button.addEventListener("click", () => {
          clearSketchDraft(true);
          if (delta === 0) selected.splice(index, 1);
          else [selected[index], selected[index + delta]] = [selected[index + delta], selected[index]];
          drawSketch();
        }); item.append(button);
      }
      list.append(item);
    }
    control("add").disabled = !row || !select.value;
    control("review").disabled = !row || selected.length === 0;
  }
  control("add").addEventListener("click", () => add(control("source").value));
  control("source").addEventListener("change", () => { clearSketchDraft(true); drawSketch(); });
  for (const id of ["distance", "name", "side"]) control(id).addEventListener(id === "side" ? "change" : "input", () => { clearSketchDraft(true); drawSketch(); });
  control("cancel").addEventListener("click", () => { clearSketchDraft(); drawSketch(); });
  document.getElementById("sketch-offset-form").addEventListener("submit", async event => {
    event.preventDefault();
    if (sketchBusy || documentMutationBusy || !currentPath || !sketchRow() || !selected.length) return;
    const offset = { document_id: sketchEditorState.document_id, revision: sketchEditorState.revision,
      source_sketch_id: sketchRow().source.id, curve_ids: [...selected], distance: control("distance").value.trim(),
      side: control("side").value, name: control("name").value.trim() };
    clearSketchDraft(true); cancelFeatureReview();
    const seq = ++sketchReviewSequence, path = currentPath; sketchBusy = true;
    try {
      const plan = await invoke("plan_sketch_offset_cmd", { path, offset });
      if (seq !== sketchReviewSequence || path !== currentPath || documentMutationBusy) return;
      const row = plan.state.sketches.find(r => r.source.id === plan.destination_sketch_id);
      reviewed = { path, offset, row };
      const point = p => `(${p.map(v => (v * 1000).toFixed(6)).join(", ")}) mm`;
      const curves = plan.curves.map(c => c.type === "circle" ? `circle centre ${point(c.center_m)}, radius ${(c.radius_m * 1000).toFixed(6)} mm`
        : c.type === "line" ? `line ${point(c.start_m)} → ${point(c.end_m)}`
        : `arc centre ${point(c.center_m)}, radius ${(c.radius_m * 1000).toFixed(6)} mm, start ${(c.start_rad * 180 / Math.PI).toFixed(6)} deg, sweep ${(c.sweep_rad * 180 / Math.PI).toFixed(6)} deg`).join("; ");
      control("effect").textContent = `${offset.side} ${offset.distance}. Independent copy: later source curve/parameter edits do not update it. Same workplane: ${row.workplane_label}. New sketch ${plan.destination_sketch_id}; owner ${plan.destination_feature_id}; curves ${plan.destination_curve_ids.join(", ")}; points ${plan.destination_point_ids.join(", ")}. ${curves}. Closed profiles: ${row.solved.profiles.length}. Existing verified volume: ${plan.evidence.volume_m3 == null ? "No solid" : (plan.evidence.volume_m3 * 1e9).toFixed(3) + " mm³"}. Source and consumers unchanged; no constraints copied. Review only until Create.`;
      control("preview").hidden = false; drawSketch();
    } catch (error) { if (seq === sketchReviewSequence) { clearSketchDraft(true); drawSketch(); setStatus(`Offset refused: ${error}`); } }
    finally { sketchBusy = false; }
  });
  control("apply").addEventListener("click", async () => {
    if (sketchBusy || documentMutationBusy || !reviewed) return;
    const draft = reviewed;
    if (draft.path !== currentPath || draft.offset.revision !== featureTree?.revision) { clearSketchDraft(); drawSketch(); return; }
    sketchBusy = true; documentMutationBusy = true;
    try {
      const result = await invoke("apply_sketch_offset_cmd", { path: draft.path, offset: draft.offset, history: documentHistoryState?.history ?? null });
      acceptDocumentHistory(result.history); await loadDocument(draft.path, { keepParamHistory: true });
      setStatus("Created verified independent offset.");
    } catch (error) { setStatus(`Offset refused: ${error}`); }
    finally { sketchBusy = false; documentMutationBusy = false; clearSketchDraft(); drawSketch(); }
  });
  return { clear, render, add, previewRow: () => reviewed?.row,
    hasDraft: () => selected.length > 0 || reviewed !== null, selected: () => [...selected] };
})();
function clearCurveEdit(keepSelection) {
  curveOptions=null;
  document.getElementById("curve-branch").value="";
  if(!keepSelection) {
    for(const id of ["curve-target","curve-cutter"])document.getElementById(id).value="";
    for(const checkbox of document.querySelectorAll("#curve-removals input"))checkbox.checked=false;
  }
}
function currentCurveQuery() {
  return {document_id:sketchEditorState?.document_id,revision:sketchEditorState?.revision,
    sketch_id:sketchRow()?.source.id,target_id:document.getElementById("curve-target").value,
    cutter_id:document.getElementById("curve-cutter").value,mode:document.getElementById("curve-mode").value,
    end:document.getElementById("curve-end").value};
}
function currentCurveOptions() {
  const query=currentCurveQuery();
  return curveOptions&&Object.keys(query).every(key=>curveOptions.query[key]===query[key])?curveOptions:null;
}
function renderCurveControls(row) {
  const catalog=row?.curve_edit_targets;
  for(const [id,ids] of [["curve-target",catalog?.targets??[]],["curve-cutter",catalog?.cutters??[]]]) {
    const select=document.getElementById(id),old=select.value;select.replaceChildren();
    const empty=document.createElement("option");empty.value="";empty.textContent="Choose source curve";select.append(empty);
    for(const value of ids) {const option=document.createElement("option");option.value=value;option.textContent=`${value} · ${row.source.entities.find(e=>e.id===value)?.type}`;select.append(option);}
    select.value=ids.includes(old)?old:"";
  }
  const removals=document.getElementById("curve-removals"),checked=new Set(Array.from(removals.querySelectorAll("input:checked"),e=>e.value));
  removals.replaceChildren();const legend=document.createElement("legend");legend.textContent="Explicit constraint removals";removals.append(legend);
  for(const constraint of row?.source.constraints??[]) {
    const label=document.createElement("label"),input=document.createElement("input");input.type="checkbox";input.value=constraint.id;input.checked=checked.has(constraint.id);
    label.append(input,document.createTextNode(`${constraint.type} · ${constraint.id}${constraint.expr?" · "+constraint.expr:""}`));removals.append(label);
  }
  const options=currentCurveOptions(),select=document.getElementById("curve-branch"),old=select.value;select.replaceChildren();
  const empty=document.createElement("option");empty.value="";empty.textContent="Choose an intersection";select.append(empty);
  for(const [index,intersection] of (options?.intersections??[]).entries()) {
    const option=document.createElement("option");option.value=String(index);option.textContent=`${index+1}: (${intersection.position_m.map(v=>(v*1000).toFixed(6)).join(", ")}) mm`;select.append(option);
  }
  select.value=options&&old!==""&&Number(old)<options.intersections.length?old:"";
  const query=currentCurveQuery();
  document.getElementById("curve-find").disabled=!row||!query.target_id||!query.cutter_id||query.target_id===query.cutter_id;
  document.getElementById("curve-review").disabled=!options||select.value==="";
  document.getElementById("curve-info").textContent=options?`${options.intersections.length} backend intersections. Choose one explicitly; retained constraints must preserve that endpoint.`:"Choose curves and constraint removals, then find intersections. Old shared endpoints are retained.";
}
function selectCurveBranch(value) {
  const options=currentCurveOptions();clearSketchDraft(true);curveOptions=options;
  if(options&&value!==""&&options.intersections[Number(value)])document.getElementById("curve-branch").value=String(value);
  drawSketch();
}
for(const id of ["curve-target","curve-cutter","curve-mode","curve-end"])document.getElementById(id).addEventListener("change",()=>{
  clearSketchDraft(true);document.getElementById("sketch-tool").value="curve_edit";drawSketch();
});
document.getElementById("curve-pick-role").addEventListener("change",()=>{clearSketchDraft(true);document.getElementById("sketch-tool").value="curve_edit";drawSketch();});
document.getElementById("curve-removals").addEventListener("change",()=>{clearSketchDraft(true);drawSketch();});
document.getElementById("curve-branch").addEventListener("change",event=>selectCurveBranch(event.target.value));
document.getElementById("curve-find").addEventListener("click",async()=>{
  if(sketchBusy||documentMutationBusy||!currentPath||!sketchRow())return;
  clearSketchDraft(true);document.getElementById("sketch-tool").value="curve_edit";drawSketch();
  const query=currentCurveQuery(),seq=++sketchReviewSequence,path=currentPath;sketchBusy=true;
  try {
    const options=await invoke("inspect_sketch_curve_edit_cmd",{path,query});
    if(seq!==sketchReviewSequence||path!==currentPath||documentMutationBusy)return;
    curveOptions=options;drawSketch();setStatus("Choose a backend intersection before review.");
  }catch(error){if(seq===sketchReviewSequence){clearSketchDraft(true);drawSketch();setStatus(`Curve discovery refused: ${error}`);}}
  finally{sketchBusy=false;}
});
document.getElementById("sketch-curve-form").addEventListener("submit",async event=>{
  event.preventDefault();if(sketchBusy||documentMutationBusy||!currentPath||!sketchRow())return;
  const options=currentCurveOptions(),branch=document.getElementById("curve-branch").value;if(!options||branch==="")return;
  cancelSketchCreationReview();reviewedSketch=null;document.getElementById("sketch-review").hidden=true;
  await reviewSketchOperations([{operation:"curve_edit",target_id:options.query.target_id,cutter_id:options.query.cutter_id,
    mode:options.query.mode,end:options.query.end,new_point_id:options.new_point_id,intersection_index:Number(branch),
    remove_constraints:Array.from(document.querySelectorAll("#curve-removals input:checked"),e=>e.value)}]);
});
function drawLineDraft(start, end) {
  const e=document.createElementNS("http://www.w3.org/2000/svg","line"); e.id="sketch-draft-line"; e.setAttribute("class","sketch-geometry construction");
  const number=s=>Number(s.split(" ")[0]); for(const [k,v] of Object.entries({x1:number(start.x),y1:-number(start.y),x2:number(end.x),y2:-number(end.y)}))e.setAttribute(k,String(v));
  document.getElementById("sketch-draft-line")?.remove(); sketchCanvas.append(e);
}
let lineStart = null;
let circleStart = null;
let rectangleStart = null;
let arcCenter = null;
let arcStart = null;
let ellipseCenter = null;
let ellipseMajor = null;
let sketchConstraintSelection = [];
const sketchCanvas = document.getElementById("sketch-canvas");
function ellipsePreview(center,major,through) {
  const mm=value=>Number(value.split(" ")[0]);
  const c={x:mm(center.x),y:mm(center.y)},m={x:mm(major.x),y:mm(major.y)},q={x:mm(through.x),y:mm(through.y)};
  const a=Math.hypot(m.x-c.x,m.y-c.y);
  if(!Number.isFinite(a)||a<=0.000001||a>1e9)return null;
  const ux=(m.x-c.x)/a,uy=(m.y-c.y)/a,x=(q.x-c.x)*ux+(q.y-c.y)*uy,y=(q.y-c.y)*ux-(q.x-c.x)*uy,k=1-(x/a)**2;
  if(!Number.isFinite(k)||k<=1e-9)return null;
  const b=Math.abs(y)/Math.sqrt(k);
  if(!Number.isFinite(b)||b<=0.000001||b>a)return null;
  return {c,a,b,angle:Math.atan2(m.y-c.y,m.x-c.x)};
}
function drawEllipseDraft(center,major,through) {
  document.getElementById("sketch-draft-ellipse")?.remove();
  const ns="http://www.w3.org/2000/svg",group=document.createElementNS(ns,"g");group.id="sketch-draft-ellipse";
  const add=(tag,attrs)=>{const e=document.createElementNS(ns,tag);for(const [key,value] of Object.entries({...attrs,class:"sketch-geometry construction"}))e.setAttribute(key,String(value));group.append(e);};
  const mm=value=>Number(value.split(" ")[0]);
  add("circle",{cx:mm(center.x),cy:-mm(center.y),r:Number(document.getElementById("sketch-span").value)/150});
  if(major) {
    add("line",{x1:mm(center.x),y1:-mm(center.y),x2:mm(major.x),y2:-mm(major.y)});
    const preview=ellipsePreview(center,major,through);
    if(preview)add("ellipse",{cx:preview.c.x,cy:-preview.c.y,rx:preview.a,ry:preview.b,transform:`rotate(${-preview.angle*180/Math.PI} ${preview.c.x} ${-preview.c.y})`});
  }
  sketchCanvas.append(group);
}
function arcPreview(center,start,direction) {
  const mm=value=>Number(value.split(" ")[0]);
  const c={x:mm(center.x),y:mm(center.y)},s={x:mm(start.x),y:mm(start.y)},d={x:mm(direction.x),y:mm(direction.y)};
  const r=Math.hypot(s.x-c.x,s.y-c.y),a=Math.atan2(s.y-c.y,s.x-c.x),b=Math.atan2(d.y-c.y,d.x-c.x);
  const clockwise=document.getElementById("sketch-arc-direction").value==="cw",tau=2*Math.PI;
  const sweep=((clockwise?a-b:b-a)%tau+tau)%tau;
  if(!Number.isFinite(r)||r<=0.000001||r>1000000||Math.hypot(d.x-c.x,d.y-c.y)<=0.000001||sweep<=1e-9||sweep>=tau-1e-9)return null;
  return {c,s,end:{x:c.x+r*Math.cos(b),y:c.y+r*Math.sin(b)},r,sweep,clockwise};
}
function arcPath(start,end,r,sweep,clockwise=false) {
  return `M ${start.x} ${-start.y} A ${r} ${r} 0 ${sweep>Math.PI?1:0} ${clockwise?1:0} ${end.x} ${-end.y}`;
}
function drawArcDraft(center,start,direction) {
  document.getElementById("sketch-draft-arc")?.remove();
  const ns="http://www.w3.org/2000/svg",group=document.createElementNS(ns,"g");group.id="sketch-draft-arc";
  const add=(tag,attributes)=>{const e=document.createElementNS(ns,tag);for(const [key,value] of Object.entries({...attributes,class:"sketch-geometry construction"}))e.setAttribute(key,String(value));group.append(e);};
  const mm=value=>Number(value.split(" ")[0]);
  add("circle",{cx:mm(center.x),cy:-mm(center.y),r:Number(document.getElementById("sketch-span").value)/150});
  if(start) {
    add("line",{x1:mm(center.x),y1:-mm(center.y),x2:mm(start.x),y2:-mm(start.y)});
    const preview=arcPreview(center,start,direction);
    if(preview) {
      add("path",{d:arcPath(preview.s,preview.end,preview.r,preview.sweep,preview.clockwise)});
      if(document.getElementById("sketch-arc-sector").checked)add("line",{x1:preview.c.x,y1:-preview.c.y,x2:preview.end.x,y2:-preview.end.y});
    }
  }
  sketchCanvas.append(group);
}
function rectangleSize(start,end) {
  const mm=value=>Number(value.split(" ")[0]);
  return {x:Math.min(mm(start.x),mm(end.x)),y:-Math.max(mm(start.y),mm(end.y)),width:Math.abs(mm(end.x)-mm(start.x)),height:Math.abs(mm(end.y)-mm(start.y))};
}
function drawRectangleDraft(start,end) {
  document.getElementById("sketch-draft-rectangle")?.remove();
  const e=document.createElementNS("http://www.w3.org/2000/svg","rect");e.id="sketch-draft-rectangle";
  for(const [key,value] of Object.entries({...rectangleSize(start,end),class:"sketch-geometry construction"}))e.setAttribute(key,String(value));
  sketchCanvas.append(e);
}
function circleRadius(start, end) {
  const mm=value=>Number(value.split(" ")[0]);
  return Math.hypot(mm(end.x)-mm(start.x),mm(end.y)-mm(start.y));
}
function drawCircleDraft(start, end) {
  document.getElementById("sketch-draft-circle")?.remove();
  const mm=value=>Number(value.split(" ")[0]);
  const group=document.createElementNS("http://www.w3.org/2000/svg","g");group.id="sketch-draft-circle";
  for(const radius of [circleRadius(start,end),Number(document.getElementById("sketch-span").value)/150]) {
    const circle=document.createElementNS("http://www.w3.org/2000/svg","circle");
    for(const [key,value] of Object.entries({cx:mm(start.x),cy:-mm(start.y),r:radius,class:"sketch-geometry construction"}))circle.setAttribute(key,String(value));
    group.append(circle);
  }
  sketchCanvas.append(group);
}
function sketchRow() { return sketchEditorState?.sketches.find(row => row.source.id === document.getElementById("sketch-select").value); }
function clearSketchDraft(keepConstraintSelection = false) {
  holeControls.cancel();
  revolveControls.cancel();
  filletControls.cancel();
  chamferControls.cancel();
  shellControls.cancel();
  patternControls.cancel();
  loftControls.cancel();
  planeControls.cancel();
  sweepControls.cancel();
  offsetControls.clear(keepConstraintSelection);
  clearCurveEdit(keepConstraintSelection);
  cancelSketchCreationReview();
  sketchReviewSequence++; reviewedSketch = null; sketchDraft = null; lineStart = null; circleStart = null; rectangleStart = null; arcCenter = null; arcStart = null; ellipseCenter = null; ellipseMajor = null;
  document.getElementById("sketch-draft-circle")?.remove();
  document.getElementById("sketch-draft-rectangle")?.remove();
  document.getElementById("sketch-draft-arc")?.remove();
  document.getElementById("sketch-draft-ellipse")?.remove();
  document.getElementById("sketch-review").hidden = true;
  if (!keepConstraintSelection) {
    sketchConstraintSelection=[];
    for(const id of ["constraint-target-a","constraint-target-b","constraint-target-c","constraint-remove"])document.getElementById(id).value="";
    document.getElementById("construction-target").value="";
    document.getElementById("corner-target").value="";
    document.getElementById("release-target").value="";
  }
}
function renderReleaseControls(row) {
  const select=document.getElementById("release-target"),old=select.value,arcs=row?.releasable_arcs??[];select.replaceChildren();
  const empty=document.createElement("option");empty.value="";empty.textContent=arcs.length?"Choose an arc":"No arc that keeps its angles";select.append(empty);
  for(const id of arcs) {const option=document.createElement("option");option.value=id;option.textContent=id;select.append(option);}
  select.value=arcs.includes(old)?old:"";
  document.getElementById("release-review").disabled=!select.value;
}
function renderCornerControls(row) {
  const select=document.getElementById("corner-target"),old=select.value,corners=row?.corner_targets.points??[];select.replaceChildren();
  const empty=document.createElement("option");empty.value="";empty.textContent=corners.length?"Choose a corner":"No corner of two lines";select.append(empty);
  for(const id of corners) {
    const point=row.solved.entities.find(e=>e.id===id),option=document.createElement("option");option.value=id;
    option.textContent=`${id} · (${(point.x*1000).toFixed(3)}, ${(point.y*1000).toFixed(3)}) mm`;select.append(option);
  }
  select.value=corners.includes(old)?old:"";
  document.getElementById("corner-review").disabled=!select.value;
}
function renderConstructionControls(row) {
  const select=document.getElementById("construction-target"),old=select.value;select.replaceChildren();
  const empty=document.createElement("option");empty.value="";empty.textContent="Choose source geometry";select.append(empty);
  for(const target of row?.construction_targets??[]) {
    const option=document.createElement("option");option.value=target.id;
    option.textContent=`${target.kind} · ${target.id} · ${target.construction?"construction":"ordinary"}`;select.append(option);
  }
  select.value=[...select.options].some(o=>o.value===old)?old:"";
  const target=row?.construction_targets.find(t=>t.id===select.value),button=document.getElementById("construction-review");
  button.disabled=!target;button.textContent=target?`Review make ${target.construction?"ordinary":"construction"}`:"Choose geometry";
  document.getElementById("construction-info").textContent=target?
    `${target.id} is ${target.construction?"construction":"ordinary"}. ${target.kind==="point"?"A point flag affects this point only; curves using it remain eligible for profiles.":"Construction curves are excluded from profiles; an ordinary open curve may still form no closed profile."} Review shows closed loops and verified solid consequences. Existing consumers must retain their exact loop.`:
    "Select a source point or curve on the canvas, or choose one above. Coordinates, expressions and constraints are preserved.";
}
function sketchSolveLabel(state) {
  if(state.status==="under_constrained")return `Underconstrained · ${state.dof} DOF`;
  if(state.status==="fully_constrained")return "Fully constrained · 0 DOF";
  if(state.status==="over_constrained")return `Overconstrained · ${state.redundant} redundant constraints`;
  return state.status;
}
const LINE_PAIRS=["parallel","perpendicular","equal_length","angle"];
function renderSketchConstraintControls(row) {
  const kind=document.getElementById("constraint-kind").value,tangent=kind==="tangent",lines=LINE_PAIRS.includes(kind),radii=kind==="equal_radius",middle=["midpoint","point_on_line"].includes(kind),mirror=kind==="symmetric",pair=kind==="distance"||kind==="coincident"||tangent||lines||radii||middle||mirror,remove=kind==="remove_constraint";
  const targets=row?.constraint_targets;
  const curves=[...targets?.circles??[],...targets?.arcs??[]];
  const ids=remove?[]:(tangent||lines?targets?.lines:radii?curves:pair?targets?.points:["radius","diameter"].includes(kind)?curves:targets?.lines)??[];
  const label=id=>{
    const entity=row.solved.entities.find(e=>e.id===id);
    return entity?.type==="point"?`${id} · (${(entity.x*1000).toFixed(3)}, ${(entity.y*1000).toFixed(3)}) mm`:id;
  };
  const fill=(id,options,describe)=>{
    const select=document.getElementById(id),old=select.value;select.replaceChildren();
    const empty=document.createElement("option");empty.value="";empty.textContent="Choose a target";select.append(empty);
    for(const value of options){const option=document.createElement("option");option.value=value;option.textContent=describe(value);select.append(option);}
    select.value=options.includes(old)?old:"";
  };
  fill("constraint-target-a",ids,label);fill("constraint-target-b",tangent?curves:middle?targets?.lines??[]:pair?ids:[],label);fill("constraint-target-c",mirror?targets?.lines??[]:[],label);
  document.getElementById("constraint-b-name").textContent=tangent?"Circle or arc":lines?"Second line":radii?"Second circle or arc":middle?"Line":"Second point";
  fill("constraint-remove",row?.source.constraints.map(c=>c.id)??[],id=>{const c=row.source.constraints.find(c=>c.id===id);return `${c.type} · ${id}${c.expr?` · ${c.expr}`:""}`;});
  document.getElementById("constraint-a-label").hidden=remove;
  document.getElementById("constraint-b-label").hidden=!pair;
  document.getElementById("constraint-c-label").hidden=!mirror;
  document.getElementById("constraint-value-label").hidden=!["distance","radius","diameter"].includes(kind);
  document.getElementById("constraint-angle-label").hidden=kind!=="angle";
  document.getElementById("constraint-remove-label").hidden=!remove;
  document.getElementById("constraint-review").disabled=!row;
  sketchConstraintSelection=["constraint-target-a","constraint-target-b","constraint-target-c"].map(id=>document.getElementById(id).value).filter(Boolean);
}
function selectSketchConstraintTarget(id,extend) {
  const row=sketchRow(),targets=row?.constraint_targets;if(!targets)return;
  const old=[...sketchConstraintSelection];clearSketchDraft(true);
  const kind=document.getElementById("constraint-kind");
  const isLine=i=>targets.lines.includes(i),isCurve=i=>targets.circles.includes(i)||targets.arcs.includes(i),isPoint=i=>targets.points.includes(i);
  const placed=["point_on_line","midpoint","symmetric"].includes(kind.value);
  if((isLine(id)||isPoint(id))&&(placed||(extend&&old.some(isLine(id)?isPoint:isLine)))) {
    const all=[...old.filter(i=>i!==id),id],points=all.filter(isPoint).slice(-2),line=all.findLast(isLine)??"";
    if(!placed)kind.value=points.length>1?"symmetric":"midpoint";
    renderSketchConstraintControls(row);
    const mirror=kind.value==="symmetric",values=mirror?[points[0],points[1],line]:[points.at(-1),line,""];
    ["a","b","c"].forEach((part,i)=>{document.getElementById(`constraint-target-${part}`).value=values[i]??"";});
    drawSketch();return;
  }
  if((isLine(id)||isCurve(id))&&(kind.value==="tangent"||(extend&&old.some(isLine(id)?isCurve:isLine)))) {
    kind.value="tangent";renderSketchConstraintControls(row);
    const pair=[...old,id];
    document.getElementById("constraint-target-a").value=pair.findLast(isLine)??"";
    document.getElementById("constraint-target-b").value=pair.findLast(isCurve)??"";
    drawSketch();return;
  }
  const pairs=[[isLine,LINE_PAIRS],[isCurve,["equal_radius"]]].find(([same])=>same(id));
  if(pairs&&(pairs[1].includes(kind.value)||(extend&&old.some(pairs[0])))) {
    if(!pairs[1].includes(kind.value))kind.value=pairs[1][0];
    renderSketchConstraintControls(row);
    const first=old.findLast(i=>pairs[0](i)&&i!==id);
    document.getElementById("constraint-target-a").value=first??id;
    document.getElementById("constraint-target-b").value=first?id:"";
    drawSketch();return;
  }
  if(isCurve(id)){if(kind.value!=="diameter")kind.value="radius";}
  else if(targets.lines.includes(id)){if(!["horizontal","vertical"].includes(kind.value))kind.value="horizontal";}
  else if(targets.points.includes(id)){if(!["distance","coincident"].includes(kind.value))kind.value="distance";}
  else {clearSketchDraft();drawSketch();return;}
  renderSketchConstraintControls(row);
  document.getElementById("constraint-target-a").value=extend&&targets.points.includes(id)&&old.length&&targets.points.includes(old[0])?old[0]:id;
  document.getElementById("constraint-target-b").value=extend&&targets.points.includes(id)&&old.length&&id!==old[0]?id:"";
  drawSketch();
}
function renderSketchEditor(state) {
  sketchEditorState = state;
  const select = document.getElementById("sketch-select"); const old = select.value; select.replaceChildren();
  state?.sketches.forEach(row => { const o=document.createElement("option"); o.value=row.source.id; o.textContent=`${row.source.name} · ${row.workplane_label}`; select.append(o); });
  if ([...select.options].some(o=>o.value===old)) select.value=old;
  drawSketch();
}
function drawSketch(row = offsetControls.previewRow() ?? sketchRow()) {
  offsetControls.render(sketchRow());
  sketchCanvas.replaceChildren(); if (!row) { document.getElementById("sketch-diagnostics").textContent="No admitted source sketch."; renderSketchConstraintControls(null); renderConstructionControls(null); renderCornerControls(null); renderReleaseControls(null); renderCurveControls(null); return; }
  const span=Number(document.getElementById("sketch-span").value); if (!Number.isFinite(span)||span<=0) return;
  sketchCanvas.setAttribute("viewBox", `${-span/2} ${-span/3} ${span} ${span*2/3}`);
  const entities=row.solved.entities;
  const points=new Map(entities.filter(e=>e.type==="point").map(e=>[e.id,e]));
  const element=(tag,attrs,id=null)=> { const e=document.createElementNS("http://www.w3.org/2000/svg",tag); Object.entries(attrs).forEach(([k,v])=>e.setAttribute(k,String(v))); if(id)e.dataset.sourceId=id; sketchCanvas.append(e); return e; };
  element("line",{x1:-span/2,y1:0,x2:span/2,y2:0,class:"sketch-axis"}); element("line",{x1:0,y1:-span/3,x2:0,y2:span/3,class:"sketch-axis"});
  for(const e of entities) {
    const style={class:e.construction?"sketch-geometry construction":"sketch-geometry"};
    if(e.type==="line") { const a=points.get(e.start),b=points.get(e.end); if(a&&b) element("line",{...style,x1:a.x*1000,y1:-a.y*1000,x2:b.x*1000,y2:-b.y*1000},e.id); }
    if(e.type==="arc") {
      const a=points.get(e.start_point),b=points.get(e.end_point),sweep=((e.end_angle-e.start_angle)%(2*Math.PI)+2*Math.PI)%(2*Math.PI);
      if(a&&b&&Number.isFinite(e.radius)&&sweep>0)element("path",{...style,d:arcPath({x:a.x*1000,y:a.y*1000},{x:b.x*1000,y:b.y*1000},e.radius*1000,sweep)},e.id);
    }
    if(e.type==="circle"||e.type==="ellipse") { const p=points.get(e.center); if(!p)continue;
      if(e.type==="circle") element("circle",{...style,cx:p.x*1000,cy:-p.y*1000,r:e.radius*1000},e.id);
      else element("ellipse",{...style,cx:p.x*1000,cy:-p.y*1000,rx:e.major_radius*1000,ry:e.minor_radius*1000,transform:`rotate(${-e.axis_angle*180/Math.PI} ${p.x*1000} ${-p.y*1000})`},e.id);
    }
  }
  const authored=new Set(row.source.entities.filter(e=>e.type==="point").map(e=>e.id));
  for(const p of points.values()) if(authored.has(p.id)) element("circle",{cx:p.x*1000,cy:-p.y*1000,r:span/150,class:p.construction?"sketch-point construction":"sketch-point"},p.id);
  renderSketchConstraintControls(sketchRow());
  renderConstructionControls(sketchRow()); renderCornerControls(sketchRow()); renderReleaseControls(sketchRow());
  renderCurveControls(sketchRow());
  for (const e of sketchCanvas.querySelectorAll("[data-source-id]")) {
    if (offsetControls.selected().includes(e.dataset.sourceId)) e.classList.add("sketch-selected");
    if (document.getElementById("sketch-tool").value === "offset" && sketchRow()?.offset_targets.includes(e.dataset.sourceId)) {
      e.setAttribute("role", "button"); e.setAttribute("tabindex", "0"); e.setAttribute("aria-label", `Add offset curve ${e.dataset.sourceId}`);
      e.addEventListener("keydown", event => { if (event.key === "Enter" || event.key === " ") { event.preventDefault(); offsetControls.add(e.dataset.sourceId); } });
    }
  }
  const constructionTarget=document.getElementById("construction-target").value;
  const curveTargets=[document.getElementById("curve-target").value,document.getElementById("curve-cutter").value];
  for(const element of sketchCanvas.querySelectorAll("[data-source-id]"))if(sketchConstraintSelection.includes(element.dataset.sourceId)||element.dataset.sourceId===constructionTarget||element.dataset.sourceId===document.getElementById("corner-target").value||element.dataset.sourceId===document.getElementById("release-target").value||curveTargets.includes(element.dataset.sourceId))element.classList.add("sketch-selected");
  const options=currentCurveOptions();
  if(options)for(const [index,intersection] of options.intersections.entries()) {
    const marker=element("circle",{cx:intersection.position_m[0]*1000,cy:-intersection.position_m[1]*1000,r:span/100,
      class:"curve-intersection"+(document.getElementById("curve-branch").value===String(index)?" chosen":""),role:"button",tabindex:0,"aria-label":`Choose intersection ${index+1}`});
    marker.dataset.curveBranch=String(index);
    marker.addEventListener("keydown",event=>{if(event.key==="Enter"||event.key===" "){event.preventDefault();selectCurveBranch(String(index));}});
  }
  document.getElementById("sketch-diagnostics").textContent=`${row.workplane_label} · origin ${row.resolved_frame.origin_m.map(v=>(v*1000).toFixed(3)).join(", ")} mm · ${sketchSolveLabel(row.solved.solve_state)} · ${(row.solved.profiles??[]).length} profiles · ${row.source.constraints.length} constraints. Arcs support pointer creation and construction selection; radius/angle field editing, cubic and stored rectangle-helper editing remain outside this form scope.`;
}
// An existing point close to the pointer is shared by lines and arcs; other
// places round to the grid. The backend decides whether a point may be shared.
function draftPoint(event) {
  const p=sketchCanvas.createSVGPoint(); p.x=event.clientX;p.y=event.clientY;const local=p.matrixTransform(sketchCanvas.getScreenCTM().inverse());
  const x=local.x,y=-local.y,row=sketchRow(),tool=document.getElementById("sketch-tool").value;
  if(tool==="line"||(tool==="arc"&&arcCenter)) {
    let reach=Number(document.getElementById("sketch-span").value)/75,found=null;
    for(const e of row?.solved.entities??[]) {
      if(e.type!=="point"||!row.constraint_targets.points.includes(e.id))continue;
      const distance=Math.hypot(e.x*1000-x,e.y*1000-y);
      if(distance<=reach){reach=distance;found=e;}
    }
    if(found)return {x:`${(found.x*1000).toFixed(9)} mm`,y:`${(found.y*1000).toFixed(9)} mm`,point:found.id};
  }
  const step=Number(document.getElementById("sketch-grid").value);
  const place=value=>Number.isFinite(step)&&step>0?Math.round(value/step)*step+0:value;
  // ViewBox coordinates explicitly labelled mm; the backend evaluates these unit-bearing form strings.
  return {x:`${place(x).toFixed(3)} mm`,y:`${place(y).toFixed(3)} mm`};
}
function markSharedPoint(p) {
  document.getElementById("sketch-shared-point")?.remove();
  if(!p?.point)return;
  const e=document.createElementNS("http://www.w3.org/2000/svg","circle"),mm=value=>Number(value.split(" ")[0]);e.id="sketch-shared-point";
  for(const [key,value] of Object.entries({cx:mm(p.x),cy:-mm(p.y),r:Number(document.getElementById("sketch-span").value)/75,class:"sketch-shared-point"}))e.setAttribute(key,String(value));
  sketchCanvas.append(e);
}
const sharedNote=(...ends)=>{const ids=ends.filter(p=>p.point).map(p=>p.point);return ids.length?` Joined to ${ids.join(" and ")}.`:"";};
sketchCanvas.addEventListener("click",event=> {
  if(documentMutationBusy||sketchBusy||!sketchRow())return;
  if(document.getElementById("sketch-tool").value==="offset") { offsetControls.add(event.target.dataset.sourceId); return; }
  if(document.getElementById("sketch-tool").value==="curve_edit") {
    if(event.target.dataset.curveBranch!==undefined){selectCurveBranch(event.target.dataset.curveBranch);return;}
    const id=event.target.dataset.sourceId,role=document.getElementById("curve-pick-role").value;
    const ids=role==="target"?sketchRow().curve_edit_targets.targets:sketchRow().curve_edit_targets.cutters;
    if(ids.includes(id)){clearSketchDraft(true);document.getElementById(role==="target"?"curve-target":"curve-cutter").value=id;drawSketch();}
    return;
  }
  reviewedSketch=null; sketchReviewSequence++; document.getElementById("sketch-review").hidden=true;
  const p=draftPoint(event),tool=document.getElementById("sketch-tool").value;
  if(tool==="ellipse") {
    if(!ellipseCenter) {
      sketchDraft=null;lineStart=null;circleStart=null;rectangleStart=null;arcCenter=null;arcStart=null;drawSketch();ellipseCenter=p;drawEllipseDraft(p,null,p);
      setStatus("Choose ellipse major-axis endpoint (local mm).");return;
    }
    if(!ellipseMajor) {
      const a=circleRadius(ellipseCenter,p);
      if(!Number.isFinite(a)||a<=0.000001||a>1e9) {clearSketchDraft();drawSketch();setStatus("Ellipse refused: choose a finite major radius above 1 nm and at most 1e6 m.");return;}
      ellipseMajor=p;drawEllipseDraft(ellipseCenter,p,p);setStatus("Choose a point on the ellipse inside the major-axis span.");return;
    }
    if(!ellipsePreview(ellipseCenter,ellipseMajor,p)) {clearSketchDraft();drawSketch();setStatus("Ellipse refused: choose an unambiguous point on the ellipse with 0 < minor radius <= major radius.");return;}
    const used=new Set(sketchRow().source.entities.map(e=>e.id));let n=1;
    while(["","_center"].some(suffix=>used.has(`ent:ellipse_${n}${suffix}`)))n++;
    const id=`ent:ellipse_${n}`;
    sketchDraft=[{operation:"ellipse_axes",id,center_x:ellipseCenter.x,center_y:ellipseCenter.y,major_x:ellipseMajor.x,major_y:ellipseMajor.y,through_x:p.x,through_y:p.y,construction:document.getElementById("sketch-construction").checked}];
    drawEllipseDraft(ellipseCenter,ellipseMajor,p);ellipseCenter=null;ellipseMajor=null;
    document.getElementById("sketch-id").value=id;setStatus("Ellipse drafted. Review before committing.");return;
  }
  if(tool==="arc") {
    if(!arcCenter) {
      sketchDraft=null;lineStart=null;circleStart=null;rectangleStart=null;drawSketch();arcCenter=p;drawArcDraft(p,null,p);
      setStatus("Choose arc start point (local mm).");return;
    }
    if(!arcStart) {
      const radius=circleRadius(arcCenter,p);
      if(!Number.isFinite(radius)||radius<=0.000001||radius>1000000) {clearSketchDraft();drawSketch();setStatus("Arc refused: choose a finite radius above 1 nm and at most 1000 m.");return;}
      arcStart=p;drawArcDraft(arcCenter,p,p);setStatus("Choose arc end direction; the radius stays fixed.");return;
    }
    if(!arcPreview(arcCenter,arcStart,p)) {clearSketchDraft();drawSketch();setStatus("Arc refused: choose distinct centre/start/end directions and a positive sub-full turn.");return;}
    const used=new Set(sketchRow().source.entities.map(e=>e.id));let n=1;
    while(["","_center","_start","_end","_start_ray","_end_ray"].some(suffix=>used.has(`ent:arc_${n}${suffix}`)))n++;
    const id=`ent:arc_${n}`;
    sketchDraft=[{operation:"arc",id,center_x:arcCenter.x,center_y:arcCenter.y,...(arcStart.point?{start_point:arcStart.point}:{start_x:arcStart.x,start_y:arcStart.y}),...(p.point?{end_point:p.point}:{end_direction_x:p.x,end_direction_y:p.y}),...(document.getElementById("sketch-arc-follow").checked?{follow_ends:true}:{}),clockwise:document.getElementById("sketch-arc-direction").value==="cw",close_sector:document.getElementById("sketch-arc-sector").checked,construction:document.getElementById("sketch-construction").checked}];
    const shared=sharedNote(arcStart,p);
    drawArcDraft(arcCenter,arcStart,p);arcCenter=null;arcStart=null;
    document.getElementById("sketch-id").value=id;setStatus(`Arc drafted.${shared} Review before committing.`);return;
  }
  if(tool==="rectangle") {
    if(!rectangleStart) {
      sketchDraft=null;lineStart=null;circleStart=null;arcCenter=null;arcStart=null;drawSketch();rectangleStart=p;
      setStatus("Choose opposite rectangle corner (local mm).");return;
    }
    const size=rectangleSize(rectangleStart,p);
    if(!Number.isFinite(size.width)||!Number.isFinite(size.height)||size.width<=0||size.height<=0) {
      clearSketchDraft();drawSketch();setStatus("Rectangle refused: choose finite positive width and height (mm).");return;
    }
    const used=new Set(sketchRow().source.entities.map(e=>e.id));let n=1;
    while(used.has(`ent:rectangle_${n}`)||[0,1,2,3].some(i=>used.has(`ent:rectangle_${n}_p${i}`)||used.has(`ent:rectangle_${n}_e${i}`)))n++;
    const id=`ent:rectangle_${n}`;
    sketchDraft=[{operation:"rectangle",id,x1:rectangleStart.x,y1:rectangleStart.y,x2:p.x,y2:p.y,construction:document.getElementById("sketch-construction").checked}];
    drawRectangleDraft(rectangleStart,p);rectangleStart=null;
    document.getElementById("sketch-id").value=id;setStatus("Rectangle drafted. Review before committing.");return;
  }
  if(tool==="circle") {
    if(!circleStart) {
      sketchDraft=null;lineStart=null;rectangleStart=null;arcCenter=null;arcStart=null;drawSketch();circleStart=p;drawCircleDraft(p,p);
      setStatus("Choose circle radius point (local mm).");return;
    }
    const radius=circleRadius(circleStart,p);
    if(!Number.isFinite(radius)||radius<=0) {clearSketchDraft();drawSketch();setStatus("Circle refused: choose a finite positive radius (mm).");return;}
    const used=new Set(sketchRow().source.entities.map(e=>e.id));let n=1;
    while([`ent:circle_${n}`,`ent:circle_${n}_center`].some(id=>used.has(id)))n++;
    const id=`ent:circle_${n}`,center=id+"_center",radiusExpr=`${radius.toFixed(6)} mm`;
    sketchDraft=[{operation:"point",id:center,...circleStart,create:true},{operation:"circle",id,center,radius:radiusExpr,construction:document.getElementById("sketch-construction").checked,create:true}];
    drawCircleDraft(circleStart,p);circleStart=null;
    document.getElementById("sketch-action").value="circle";document.getElementById("sketch-id").value=id;
    document.getElementById("sketch-a").value=center;document.getElementById("sketch-x").value=radiusExpr;document.getElementById("sketch-create").checked=true;
    setStatus("Circle drafted. Review before committing.");return;
  }
  if(tool==="line") {
    if(!lineStart){lineStart=p;setStatus("Choose line endpoint (local mm).");return;}
    if(lineStart.x===p.x&&lineStart.y===p.y){clearSketchDraft();drawSketch();setStatus("Line refused: choose two different places.");return;}
    const source=sketchRow().source, used=new Set(source.entities.map(e=>e.id)); let n=1;while([`ent:line_${n}`,`ent:line_${n}_a`,`ent:line_${n}_b`].some(id=>used.has(id)))n++;
    const id=`ent:line_${n}`,start=lineStart,ends=[[start,"_a"],[p,"_b"]];
    sketchDraft=[...ends.filter(([q])=>!q.point).map(([q,suffix])=>({operation:"point",id:id+suffix,x:q.x,y:q.y,create:true})),
      {operation:"line",id,start:start.point??id+"_a",end:p.point??id+"_b",construction:document.getElementById("sketch-construction").checked}];lineStart=null;
    drawLineDraft(start,p);
    document.getElementById("sketch-id").value=id;setStatus(`Line drafted.${sharedNote(start,p)} Review before committing.`); return;
  }
  const id=event.target.dataset.sourceId;
  const source=sketchRow().source.entities.find(e=>e.id===id);
  if(source)selectSketchConstraintTarget(id,event.shiftKey);
  if(source) {
    document.getElementById("construction-target").value=sketchRow().construction_targets.some(t=>t.id===id)?id:"";
    document.getElementById("corner-target").value=sketchRow().corner_targets.points.includes(id)?id:"";
    document.getElementById("release-target").value=sketchRow().releasable_arcs.includes(id)?id:"";
    drawSketch();
  }
  if(source?.type==="point") { document.getElementById("sketch-action").value="point";document.getElementById("sketch-id").value=id;document.getElementById("sketch-create").checked=false; }
  else if(source?.type==="line"||source?.type==="arc") { document.getElementById("sketch-action").value="construction";document.getElementById("sketch-id").value=id;document.getElementById("sketch-a").value=id;document.getElementById("sketch-construction").checked=source.construction;sketchDraft=null;return; }
  else if(source?.type==="circle"||source?.type==="ellipse") {
    document.getElementById("sketch-action").value=source.type;document.getElementById("sketch-id").value=id;document.getElementById("sketch-a").value=source.center;document.getElementById("sketch-create").checked=false;
    const expr=v=>typeof v==="number"?`${v*1000} mm`:v;
    document.getElementById("sketch-x").value=expr(source.radius??source.major_radius);document.getElementById("sketch-y").value=expr(source.minor_radius??0);document.getElementById("sketch-angle").value=typeof source.axis_angle==="number"?`${source.axis_angle} rad`:source.axis_angle??"0 deg";document.getElementById("sketch-construction").checked=source.construction;sketchDraft=null;return;
  }
  if(document.getElementById("sketch-action").value==="point") {document.getElementById("sketch-x").value=p.x;document.getElementById("sketch-y").value=p.y;sketchDraft=null;}
});
sketchCanvas.addEventListener("pointermove", event=>{
  if(sketchBusy||documentMutationBusy)return;
  if(sketchRow()&&["line","arc"].includes(document.getElementById("sketch-tool").value))markSharedPoint(draftPoint(event));
  if(lineStart)drawLineDraft(lineStart,draftPoint(event));
  if(circleStart)drawCircleDraft(circleStart,draftPoint(event));
  if(rectangleStart)drawRectangleDraft(rectangleStart,draftPoint(event));
  if(arcCenter)drawArcDraft(arcCenter,arcStart,draftPoint(event));
  if(ellipseCenter)drawEllipseDraft(ellipseCenter,ellipseMajor,draftPoint(event));
});
function sketchForm() {
  const value=id=>document.getElementById("sketch-"+id).value.trim(),operation=value("action"),id=value("id"),create=document.getElementById("sketch-create").checked,construction=document.getElementById("sketch-construction").checked;
  switch(operation){
    case "point":return {operation,id,x:value("x"),y:value("y"),create};
    case "circle":return {operation,id,center:value("a"),radius:value("x"),construction,create};
    case "ellipse":return {operation,id,center:value("a"),major_radius:value("x"),minor_radius:value("y"),axis_angle:value("angle"),construction,create};
    case "construction":return {operation,id,construction};
    case "horizontal":case "vertical":return {operation,id,line:value("a")};
    case "coincident":return {operation,id,a:value("a"),b:value("b")};
    case "distance":return {operation,id,a:value("a"),b:value("b"),expr:value("x")};
    case "radius":return {operation,id,target:value("a"),expr:value("x")};
    case "remove_constraint":return {operation,id};
  }
}
document.getElementById("sketch-form").addEventListener("submit",async event=> {
  event.preventDefault();if(sketchBusy||documentMutationBusy||!currentPath||!sketchRow())return;
  if(circleStart) {setStatus("Choose circle radius point or discard the draft before review.");return;}
  if(rectangleStart) {setStatus("Choose opposite rectangle corner or discard the draft before review.");return;}
  if(arcCenter||(document.getElementById("sketch-tool").value==="arc"&&!sketchDraft)) {setStatus("Finish arc centre/start/end direction, or choose Select to use the numeric fields.");return;}
  if(ellipseCenter||(document.getElementById("sketch-tool").value==="ellipse"&&!sketchDraft)) {setStatus("Finish ellipse centre/major endpoint/point on ellipse, or choose Select to use the numeric fields.");return;}
  await reviewSketchOperations(sketchDraft??[sketchForm()]);
});
async function reviewSketchOperations(operations) {
  offsetControls.clear(false);
  cancelFeatureReview();const seq=++sketchReviewSequence,path=currentPath;
  const edit={document_id:sketchEditorState.document_id,revision:sketchEditorState.revision,sketch_id:sketchRow().source.id,operations};sketchBusy=true;
  try {const plan=await invoke("plan_sketch_edit_cmd",{path,edit});if(seq!==sketchReviewSequence||path!==currentPath||documentMutationBusy)return;
    reviewedSketch={path,edit}; const row=plan.state.sketches.find(r=>r.source.id===edit.sketch_id);drawSketch(row);
    const loops=profiles=>profiles.length?profiles.map(p=>`${p.profile_ref} [${p.entity_ids.join(", ")}]`).join("; "):"none";
    const profiles=edit.operations.some(o=>o.operation==="construction"||o.operation==="curve_edit")?
      ` Closed profiles: ${plan.profile_effect.before.length} → ${plan.profile_effect.after.length}. Before: ${loops(plan.profile_effect.before)}. After: ${loops(plan.profile_effect.after)}. Consumers: ${plan.profile_effect.consumers.length?plan.profile_effect.consumers.map(c=>`${c.feature_id} → ${c.profile_ref}${c.suppressed?" (suppressed)":""}`).join("; ")+" (existing loop bindings retained)":"none"}.`:"";
    const curve=plan.curve_edit_effect;
    const cut=curve?` ${curve.options.query.mode} ${curve.options.query.end} of ${curve.options.query.target_id} against ${curve.options.query.cutter_id}; intersection ${curve.selected_index+1}; verified solved endpoint (${curve.solved_position_m.map(v=>(v*1000).toFixed(6)).join(", ")}) mm.`:"";
    document.getElementById("sketch-effect").textContent=`${sketchSolveLabel(row.solved.solve_state)}. Verified volume: ${plan.evidence.volume_m3==null?"No solid":(plan.evidence.volume_m3*1e9).toFixed(3)+" mm³"}.${cut}${profiles} ${edit.operations.length} operations; source unchanged until Apply.`;document.getElementById("sketch-review").hidden=false;
  }catch(error){if(seq===sketchReviewSequence){clearSketchDraft();drawSketch();setStatus(`Sketch refused: ${error}`);}}finally{sketchBusy=false;}
}
document.getElementById("construction-target").addEventListener("change",()=>{
  const target=document.getElementById("construction-target").value;clearSketchDraft();
  document.getElementById("construction-target").value=target;drawSketch();
});
document.getElementById("sketch-construction-form").addEventListener("submit",async event=>{
  event.preventDefault();if(sketchBusy||documentMutationBusy||!currentPath||!sketchRow())return;
  const target=sketchRow().construction_targets.find(t=>t.id===document.getElementById("construction-target").value);
  if(!target){setStatus("Choose admitted source geometry.");return;}
  const form={operation:"construction",id:target.id,construction:!target.construction};
  clearSketchDraft(true);document.getElementById("sketch-tool").value="select";drawSketch();
  await reviewSketchOperations([form]);
});
document.getElementById("corner-target").addEventListener("change",()=>{
  const corner=document.getElementById("corner-target").value;clearSketchDraft();
  document.getElementById("corner-target").value=corner;drawSketch();
});
document.getElementById("corner-radius").addEventListener("input",()=>{clearSketchDraft(true);drawSketch();});
document.getElementById("sketch-corner-form").addEventListener("submit",async event=>{
  event.preventDefault();if(sketchBusy||documentMutationBusy||!currentPath||!sketchRow())return;
  const corner=document.getElementById("corner-target").value,radius=document.getElementById("corner-radius").value.trim();
  if(!sketchRow().corner_targets.points.includes(corner)){setStatus("Choose a corner of two lines.");return;}
  clearSketchDraft(true);document.getElementById("sketch-tool").value="select";drawSketch();
  await reviewSketchOperations([{operation:"round_corner",id:sketchRow().corner_targets.suggested_id,corner,radius}]);
});
document.getElementById("release-target").addEventListener("change",()=>{
  const arc=document.getElementById("release-target").value;clearSketchDraft();
  document.getElementById("release-target").value=arc;drawSketch();
});
document.getElementById("sketch-release-form").addEventListener("submit",async event=>{
  event.preventDefault();if(sketchBusy||documentMutationBusy||!currentPath||!sketchRow())return;
  const id=document.getElementById("release-target").value;
  if(!sketchRow().releasable_arcs.includes(id)){setStatus("Choose an arc that keeps its angles.");return;}
  clearSketchDraft(true);document.getElementById("sketch-tool").value="select";drawSketch();
  await reviewSketchOperations([{operation:"release_arc",id}]);
});
document.getElementById("sketch-constraint-form").addEventListener("submit",async event=>{
  event.preventDefault();if(sketchBusy||documentMutationBusy||!currentPath||!sketchRow())return;
  const row=sketchRow(),operation=document.getElementById("constraint-kind").value,a=document.getElementById("constraint-target-a").value,b=document.getElementById("constraint-target-b").value,expr=document.getElementById("constraint-value").value.trim();
  let form={operation,id:row.suggested_constraint_id};
  if(operation==="remove_constraint") {
    form.id=document.getElementById("constraint-remove").value;
    if(!row.source.constraints.some(c=>c.id===form.id)){setStatus("Choose an existing constraint.");return;}
  }else {
    const mirror=document.getElementById("constraint-target-c").value;
    if(!a||(operation==="symmetric"&&!mirror)||(["point_on_line","midpoint","symmetric","distance","coincident","tangent","equal_radius",...LINE_PAIRS].includes(operation)&&(!b||a===b))){setStatus("Choose the required distinct source targets.");return;}
    if(operation==="horizontal"||operation==="vertical")form.line=a;
    else if(operation==="tangent"){form.line=a;form.curve=b;}
    else if(operation==="midpoint"||operation==="point_on_line"){form.point=a;form.line=b;}
    else if(operation==="symmetric"){form.a=a;form.b=b;form.line=mirror;}
    else if(operation==="radius"||operation==="diameter"){form.target=a;form.expr=expr;}
    else {form.a=a;form.b=b;if(operation==="distance")form.expr=expr;if(operation==="angle")form.expr=document.getElementById("constraint-angle").value.trim();}
  }
  clearSketchDraft(true);document.getElementById("sketch-tool").value="select";drawSketch();
  await reviewSketchOperations([form]);
});
for(const id of ["constraint-kind","constraint-target-a","constraint-target-b","constraint-target-c","constraint-remove"])document.getElementById(id).addEventListener("change",()=>{clearSketchDraft(true);drawSketch();});
for(const id of ["constraint-value","constraint-angle"])document.getElementById(id).addEventListener("input",()=>{clearSketchDraft(true);drawSketch();});
document.getElementById("sketch-apply").addEventListener("click",async()=> {
  if(sketchBusy||documentMutationBusy||!reviewedSketch)return;const reviewed=reviewedSketch;
  if(reviewed.path!==currentPath||reviewed.edit.revision!==featureTree?.revision){clearSketchDraft();return;}
  sketchBusy=true;documentMutationBusy=true;
  try {const result=await invoke("apply_sketch_edit_cmd",{path:reviewed.path,edit:reviewed.edit,history:documentHistoryState?.history??null});acceptDocumentHistory(result.history);await loadDocument(reviewed.path,{keepParamHistory:true});setStatus("Applied verified sketch edit.");}
  catch(error){setStatus(`Sketch refused: ${error}`);}finally{sketchBusy=false;documentMutationBusy=false;clearSketchDraft();drawSketch();}
});
["sketch-select","sketch-tool","sketch-span","sketch-grid","sketch-arc-direction","sketch-arc-sector","sketch-arc-follow"].forEach(id=>document.getElementById(id).addEventListener("change",()=>{clearSketchDraft();drawSketch();}));
document.getElementById("sketch-form").addEventListener("input",()=>{clearSketchDraft();drawSketch();});
document.getElementById("sketch-clear").addEventListener("click",()=>{clearSketchDraft();drawSketch();});
document.addEventListener("keydown",event=>{
  if(event.key==="Escape"&&(offsetControls.hasDraft()||circleStart||rectangleStart||arcCenter||ellipseCenter||sketchDraft||reviewedSketch||sketchConstraintSelection.length||document.getElementById("construction-target").value||document.getElementById("corner-target").value||document.getElementById("release-target").value||curveOptions||document.getElementById("curve-target").value||document.getElementById("curve-cutter").value)) {clearSketchDraft();drawSketch();setStatus("Discarded sketch draft.");}
});

// Creation drafts contain only typed intent; the backend owns IDs and source.
let sketchCreationState = null;
let reviewedSketchCreation = null;
let sketchCreationSequence = 0;
let sketchCreateBusy = false;
function cancelSketchCreationReview() {
  sketchCreationSequence++;
  reviewedSketchCreation = null;
  document.getElementById("sketch-new-preview").hidden = true;
}
function renderSketchCreation(state) {
  cancelSketchCreationReview();
  sketchCreationState = state;
  const select = document.getElementById("sketch-new-plane"), previous = select.value;
  select.replaceChildren();
  state?.planes.forEach(plane => {
    const option = document.createElement("option");
    option.value = plane; option.textContent = plane; select.append(option);
  });
  state?.datum_planes.forEach(plane => {
    const option = document.createElement("option");
    option.value = `datum:${plane.feature_id}`; option.textContent = `Datum · ${plane.name}`; select.append(option);
  });
  if ([...select.options].some(option => option.value === previous)) select.value = previous;
  document.getElementById("sketch-new-review").disabled = !state || state.revision !== featureTree?.revision;
}
document.getElementById("sketch-new-form").addEventListener("input", cancelSketchCreationReview);
document.getElementById("sketch-new-plane").addEventListener("change", cancelSketchCreationReview);
document.getElementById("sketch-new-cancel").addEventListener("click", cancelSketchCreationReview);
document.getElementById("sketch-new-form").addEventListener("submit", async event => {
  event.preventDefault();
  if (!currentPath || !sketchCreationState || sketchCreateBusy || sketchBusy || featureBusy || documentMutationBusy) return;
  cancelFeatureReview(); clearSketchDraft();
  const sequence = ++sketchCreationSequence, path = currentPath, load = documentLoadSequence;
  const choice = document.getElementById("sketch-new-plane").value;
  const workplane = choice.startsWith("datum:") ? {datum_plane:choice.slice(6)} : {plane:choice};
  const create = {
    document_id: sketchCreationState.document_id, revision: sketchCreationState.revision,
    sketch_id: sketchCreationState.suggested_sketch_id, feature_id: sketchCreationState.suggested_feature_id,
    name: document.getElementById("sketch-new-name").value.trim(),
    ...workplane,
  };
  sketchCreateBusy = true;
  try {
    const plan = await invoke("plan_sketch_create_cmd", {path, create});
    if (sequence !== sketchCreationSequence || path !== currentPath || load !== documentLoadSequence || documentMutationBusy || create.revision !== featureTree?.revision) return;
    reviewedSketchCreation = {path, create: plan.create, load, choice};
    const row = plan.state.sketches.find(row => row.source.id === create.sketch_id);
    const physical = plan.evidence.volume_m3 == null ? "No solid yet" : `Part volume ${(plan.evidence.volume_m3 * 1e9).toFixed(3)} mm³`;
    document.getElementById("sketch-new-effect").textContent = `${create.name} · ${row.workplane_label} · origin ${row.resolved_frame.origin_m.map(v=>(v*1000).toFixed(3)).join(", ")} mm · ${row.solved.solve_state.status} · ${physical}. Source unchanged until Create.`;
    document.getElementById("sketch-new-preview").hidden = false;
  } catch (error) {
    if (sequence === sketchCreationSequence && path === currentPath && load === documentLoadSequence) {
      cancelSketchCreationReview(); setStatus(`Sketch creation refused: ${error}`);
    }
  } finally { sketchCreateBusy = false; }
});
document.getElementById("sketch-new-apply").addEventListener("click", async () => {
  if (sketchCreateBusy || sketchBusy || featureBusy || documentMutationBusy || !reviewedSketchCreation) return;
  const reviewed = reviewedSketchCreation;
  if (reviewed.path !== currentPath || reviewed.load !== documentLoadSequence || reviewed.create.revision !== featureTree?.revision
      || reviewed.create.name !== document.getElementById("sketch-new-name").value.trim()
      || reviewed.choice !== document.getElementById("sketch-new-plane").value) {
    cancelSketchCreationReview(); return;
  }
  sketchCreateBusy = true; documentMutationBusy = true;
  let created = false;
  try {
    const result = await invoke("apply_sketch_create_cmd", {path:reviewed.path, create:reviewed.create, history:documentHistoryState?.history??null});
    created = true;
    acceptDocumentHistory(result.history);
    await loadDocument(reviewed.path, {keepParamHistory:true});
    document.getElementById("sketch-select").value = reviewed.create.sketch_id;
    clearSketchDraft(); drawSketch(); setStatus("Created verified sketch.");
  } catch (error) { setStatus(created ? `Sketch created. Refresh the document view: ${error}` : `Sketch creation refused: ${error}`); }
  finally { sketchCreateBusy = false; documentMutationBusy = false; cancelSketchCreationReview(); }
});
