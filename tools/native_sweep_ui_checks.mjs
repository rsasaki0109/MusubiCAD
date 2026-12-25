// ADR-125 actual product form and unchanged real IPC on Linux and Windows.
import assert from 'node:assert/strict';
import {cpSync, realpathSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

export async function checkNativeSweep({evaluate,until,source,logicalSource,partPath}) {
  // Pipe radius 5 mm and bore radius 3 mm along 30 + 10 pi + 25 = 86.415927 mm:
  // 25 pi L = 6787.091 mm3 and 9 pi L = 2443.353 mm3.
  const checks=[], fixture=fileURLToPath(new URL('../examples/native_sweep_sketches.ocad.d',import.meta.url));
  assert.notEqual(realpathSync(partPath),realpathSync(fixture));
  await until('!documentMutationBusy && !featureBusy && !sketchBusy && !sketchCreateBusy && !holeControls.busy() && !revolveControls.busy() && !filletControls.busy() && !chamferControls.busy() && !shellControls.busy() && !patternControls.busy() && !loftControls.busy() && !planeControls.busy() && !sweepControls.busy()','Prior fixture idle');
  cpSync(fixture,partPath,{recursive:true});
  await evaluate('globalThis.__sweepLoaded=false;loadDocument(currentPath).then(()=>{globalThis.__sweepLoaded=true;})');
  await until('globalThis.__sweepLoaded && featureTree?.rows.some(r=>r.id==="feature:corner") && document.querySelectorAll("#sweep-choice option").length===6 && document.getElementById("status").textContent.startsWith("Loaded ")','Sweep sketches loaded');
  const $=id=>`document.getElementById(${JSON.stringify(id)})`;
  const text=id=>evaluate(`${$(id)}.textContent`);
  const hidden=()=>evaluate(`${$('sweep-preview')}.hidden`);
  async function change(id,value,event='change') { await evaluate(`${$(id)}.value=${JSON.stringify(value)};${$(id)}.dispatchEvent(new Event(${JSON.stringify(event)},{bubbles:true}))`); }
  async function choose(outline,path,mode) {
    await change('sweep-choice',JSON.stringify({sketch_feature:`feature:${outline}`,profile_ref:`sketch:${outline}/profile:outer`,path_sketch_feature:`feature:${path}`}));
    await change('sweep-mode',mode);await change('sweep-name','Reviewed pipe','input');
  }
  async function stable() { return {source:source(),history:await evaluate('JSON.stringify(documentHistoryState)')}; }
  async function review() {
    const before=source();await evaluate(`${$('sweep-form')}.requestSubmit()`);
    await until('!sweepControls.busy() && !document.getElementById("sweep-preview").hidden','Sweep review');assert.equal(source(),before);
  }
  async function history(operation) {await evaluate(`${$(operation+'-btn')}.click()`);await until(`!documentMutationBusy && document.getElementById("status").textContent===${JSON.stringify(operation==='undo'?'Undid document edit':'Redid document edit')}`,'Sweep history');}
  async function create() {
    await evaluate(`${$('sweep-apply')}.click()`);await until('!sweepControls.busy() && !documentMutationBusy && document.getElementById("status").textContent==="Created verified sweep."','Sweep apply');
    return logicalSource();
  }
  const initial=logicalSource();

  await choose('pipe','path','new_body');await review();
  assert.match(await text('sweep-effect'),/Pipe outline along Bent path, 86\.415927 mm long\. The sweep has 6787\.09\d+ mm³\. Volume becomes 6787\.09\d+ mm³/);
  await evaluate(`${$('sweep-cancel')}.click()`);assert(await hidden());assert.deepEqual(logicalSource(),initial);
  checks.push('native sweep review measures the pipe along its bent path and stays read-only');

  await review();const pipe=await create();
  for(const file of ['sketches.json','parameters.json','semantic_refs.json'])assert.deepEqual(pipe[file],initial[file]);
  const node=pipe['features.json'].feature_nodes.find(n=>n.id==='feature:sweep_1')?.definition;
  assert.deepEqual(pipe['features.json'].feature_nodes.filter(n=>n.id!=='feature:sweep_1'),initial['features.json'].feature_nodes);
  assert.deepEqual([node.operation,node.sketch_feature,node.path_sketch_feature],['new_body','feature:pipe','feature:path']);
  await history('undo');assert.deepEqual(logicalSource(),initial);await history('redo');assert.deepEqual(logicalSource(),pipe);
  await choose('bore','path','cut');await review();
  assert.match(await text('sweep-effect'),/Removes 2443\.352\d* mm³ from Reviewed pipe/);
  const cut=(await create())['features.json'].feature_nodes.find(n=>n.id==='feature:sweep_2').definition;
  assert.equal(cut.operation,'cut');assert.equal(cut.target_feature,'feature:sweep_1');
  await history('undo');await history('undo');assert.deepEqual(logicalSource(),initial);
  checks.push('native Create makes a bent pipe, bores it and supports canonical Undo/Redo');

  await choose('pipe','corner','new_body');const before=await stable();
  await evaluate(`${$('sweep-form')}.requestSubmit()`);await until('!sweepControls.busy() && document.getElementById("status").textContent.startsWith("Sweep refused:")','Native sweep refusal');
  assert.match(await text('status'),/sharp corner/);assert.deepEqual(await stable(),before);assert(await hidden());await evaluate('setStatus("ready")');
  checks.push('native sharp path refuses without source or history changes');

  for(const act of [()=>change('sweep-name','Changed name','input'),()=>choose('bore','path','new_body'),()=>change('sketch-span','300')]) {
    await choose('pipe','path','new_body');await review();await act();assert(await hidden());
  }
  await choose('pipe','path','new_body');
  await evaluate(`${$('sweep-form')}.requestSubmit();document.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape",bubbles:true}))`);
  await until('!sweepControls.busy()','Late sweep review after Escape');assert(await hidden());assert.deepEqual(logicalSource(),initial);
  checks.push('native choice, field and view changes and Escape invalidate a sweep review, including one still in flight');
  return checks;
}
