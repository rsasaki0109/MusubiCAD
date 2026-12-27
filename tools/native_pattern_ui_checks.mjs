// ADR-122 actual product form and unchanged real IPC on Linux and Windows.
import assert from 'node:assert/strict';
import {cpSync, realpathSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

export async function checkNativePattern({evaluate,until,source,logicalSource,partPath}) {
  // 60 x 40 x 8 mm plate and one 3 mm radius pin, 12 mm long, at (18, 14).
  // Two holes: 19200 - 2*72*pi = 18747.610658 mm3. Four pins: 19200 + 4*36*pi = 19652.389342 mm3.
  const checks=[], fixture=fileURLToPath(new URL('../examples/native_pattern_stock.ocad.d',import.meta.url));
  assert.notEqual(realpathSync(partPath),realpathSync(fixture));
  await until('!documentMutationBusy && !featureBusy && !sketchBusy && !sketchCreateBusy && !holeControls.busy() && !revolveControls.busy() && !filletControls.busy() && !chamferControls.busy() && !shellControls.busy() && !patternControls.busy()','Prior fixture idle');
  cpSync(fixture,partPath,{recursive:true});
  await evaluate('globalThis.__patternLoaded=false;loadDocument(currentPath).then(()=>{globalThis.__patternLoaded=true;})');
  await until('globalThis.__patternLoaded && featureTree?.rows.some(r=>r.id==="feature:pin") && document.querySelectorAll("#pattern-source option").length===1 && document.getElementById("status").textContent.startsWith("Loaded ")','Pattern stock loaded');
  const $=id=>`document.getElementById(${JSON.stringify(id)})`;
  const text=id=>evaluate(`${$(id)}.textContent`);
  const hidden=(id='pattern-preview')=>evaluate(`${$(id)}.hidden`);
  async function change(id,value,event='change') { await evaluate(`${$(id)}.value=${JSON.stringify(value)};${$(id)}.dispatchEvent(new Event(${JSON.stringify(event)},{bubbles:true}))`); }
  async function choose({mode='cut',layout='linear',direction='+x',spacing='hole_pitch',count='2'}={}) {
    await change('pattern-mode',mode);await change('pattern-layout',layout);await change('pattern-direction',direction);
    await change('pattern-spacing',spacing,'input');await change('pattern-count',count,'input');await change('pattern-name','Reviewed copies','input');
  }
  async function stable() { return {source:source(),history:await evaluate('JSON.stringify(documentHistoryState)')}; }
  async function review() {
    const before=source();await evaluate(`${$('pattern-form')}.requestSubmit()`);
    await until('!patternControls.busy() && !document.getElementById("pattern-preview").hidden','Pattern review');assert.equal(source(),before);
  }
  async function history(operation) {await evaluate(`${$(operation+'-btn')}.click()`);await until(`!documentMutationBusy && document.getElementById("status").textContent===${JSON.stringify(operation==='undo'?'Undid document edit':'Redid document edit')}`,'Pattern history');}
  async function create() {
    await evaluate(`${$('pattern-apply')}.click()`);await until('!patternControls.busy() && !documentMutationBusy && document.getElementById("status").textContent==="Created verified pattern."','Pattern apply');
    return logicalSource();
  }
  const initial=logicalSource();

  assert.equal(await evaluate('document.querySelector("#pattern-source option").textContent'),'Pin on Plate');
  await choose();assert.equal(await hidden('pattern-spacing-label'),false);await review();
  assert.match(await text('pattern-effect'),/2 copies of Pin cut from Plate, every 20\.000000 mm \(hole_pitch\) along \+X\. Each removes 226\.194671 mm³; the last is centred at 38\.000000, 14\.000000, 4\.000000 mm\. Volume becomes 18747\.610658 mm³/);
  await evaluate(`${$('pattern-cancel')}.click()`);assert(await hidden());assert.deepEqual(logicalSource(),initial);
  checks.push('native pattern form reviews a two-hole row of 226.194671 mm3 each and stays read-only');

  async function checkCreated(type,extra) {
    const now=await create();
    for (const file of ['sketches.json','parameters.json','semantic_refs.json']) assert.deepEqual(now[file],initial[file]);
    assert.deepEqual(now['features.json'].feature_nodes.filter(n=>n.id!=='feature:pattern_1'),initial['features.json'].feature_nodes);
    const node=now['features.json'].feature_nodes.find(n=>n.id==='feature:pattern_1').definition;
    assert.equal(node.type,type);for(const [key,value] of Object.entries(extra))assert.deepEqual(node[key],value);
    assert(await evaluate(`${$('pattern-review')}.disabled`));assert.match(await text('pattern-info'),/^Needs two separate solids/);
    await history('undo');assert.deepEqual(logicalSource(),initial);await history('redo');assert.deepEqual(logicalSource(),now);await history('undo');
  }
  await choose();await review();await checkCreated('linear_pattern',{spacing_expr:'hole_pitch',direction_m:[1,0,0],count:2,operation:'cut'});
  await choose({mode:'join',layout:'circular',count:'4'});assert(await hidden('pattern-direction-label'));assert(await hidden('pattern-spacing-label'));
  assert.match(await text('pattern-info'),/vertical axis at X, Y = 30\.000000, 20\.000000 mm, the middle of Plate/);
  await review();assert.match(await text('pattern-effect'),/4 copies of Pin joined to Plate, every 90\.000° around.*Each adds 113\.097336 mm³.*Volume becomes 19652\.389342 mm³/);
  await checkCreated('circular_pattern',{axis_direction_m:[0,0,1],count:4,operation:'union'});
  checks.push('native Create appends one live row or ring and supports canonical Undo/Redo');

  // A made row of 7 mm steps: 3 holes, then 5, then too many for the plate.
  await choose({spacing:'7 mm',count:'3'});await review();const three=await create();
  const row=`document.querySelector('[data-feature-id="feature:pattern_1"]')`;
  const setCount=value=>evaluate(`(()=>{const e=${row}.querySelector('[data-count]');e.value=${JSON.stringify(value)};e.dispatchEvent(new Event("input",{bubbles:true}));e.closest('label').nextElementSibling.click();})()`);
  assert.equal(await evaluate(`${row}.querySelector('[data-count]').value`),'3');
  await setCount('5');await until('!featureBusy && !document.getElementById("feature-review").hidden','Count review');assert.deepEqual(logicalSource(),three);
  assert.match(await text('feature-effect'),new RegExp(`5 copies, the original included\\. Result: ${(19200-5*72*Math.PI).toFixed(3).replace('.','\\.')} mm³`));
  await evaluate('setStatus("applying");document.getElementById("feature-apply").click()');
  await until('!featureBusy && !documentMutationBusy && document.getElementById("status").textContent==="Applied verified feature edit."','Count apply');
  const five=logicalSource();assert.equal(five['features.json'].feature_nodes.find(n=>n.id==='feature:pattern_1').definition.count,5);
  for(const wrong of ['8','2.5','1']){await evaluate('setStatus("ready")');await setCount(wrong);await until('!featureBusy && document.getElementById("status").textContent.startsWith("Edit refused:")','Count refusal');assert(await hidden('feature-review'));assert.deepEqual(logicalSource(),five);}
  await history('undo');assert.deepEqual(logicalSource(),three);await history('undo');assert.deepEqual(logicalSource(),initial);
  checks.push('a made row changes its number of copies in the feature tree, refuses copies off the plate, and Undo restores it');

  for(const bad of [{spacing:'20'},{spacing:'20 deg'},{spacing:'0 mm'},{spacing:'5 mm'},{spacing:'100 mm'},{count:'3'},{layout:'circular',count:'16'}]) {
    await choose(bad);const before=await stable();
    await evaluate(`${$('pattern-form')}.requestSubmit()`);await until('!patternControls.busy() && document.getElementById("status").textContent.startsWith("Pattern refused:")','Native pattern refusal');
    assert.deepEqual(await stable(),before);assert(await hidden());await evaluate('setStatus("ready")');
  }
  checks.push('native unitless, wrong-kind, zero, overlapping, missing and edge-crossing copies refuse without source or history changes');

  for(const act of [()=>change('pattern-name','Changed name','input'),()=>change('pattern-spacing','10 mm','input'),()=>change('pattern-count','3','input'),()=>change('pattern-mode','join'),()=>change('pattern-layout','circular'),()=>change('sketch-span','300')]) {
    await choose();await review();await act();assert(await hidden());
  }
  await choose();
  await evaluate(`${$('pattern-form')}.requestSubmit();document.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape",bubbles:true}))`);
  await until('!patternControls.busy()','Late pattern review after Escape');assert(await hidden());assert.deepEqual(logicalSource(),initial);
  checks.push('native field and view changes and Escape invalidate a pattern review, including one still in flight');
  return checks;
}
