// ADR-128 actual product form and unchanged real IPC on Linux and Windows.
import assert from 'node:assert/strict';
import {cpSync, realpathSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

export async function checkNativeExtrude({evaluate,until,source,logicalSource,partPath}) {
  // Block 40 x 30 x 15, boss 24 x 20 x 10 on it, and a bore of radius 7 that runs
  // 30 mm down from the plane at 40 mm, so through the boss and 5 mm of the block.
  const checks=[], fixture=fileURLToPath(new URL('../examples/native_loft_sections.ocad.d',import.meta.url));
  assert.notEqual(realpathSync(partPath),realpathSync(fixture));
  await until('!documentMutationBusy && !featureBusy && !sketchBusy && !sketchCreateBusy && !holeControls.busy() && !revolveControls.busy() && !filletControls.busy() && !chamferControls.busy() && !shellControls.busy() && !patternControls.busy() && !loftControls.busy() && !planeControls.busy() && !sweepControls.busy()','Prior fixture idle');
  cpSync(fixture,partPath,{recursive:true});
  await evaluate('globalThis.__extrudeLoaded=false;loadDocument(currentPath).then(()=>{globalThis.__extrudeLoaded=true;})');
  await until('globalThis.__extrudeLoaded && featureTree?.rows.some(r=>r.id==="feature:bore_top") && document.querySelectorAll("#feature-profile option").length===6 && document.getElementById("status").textContent.startsWith("Loaded ")','Extrude outlines loaded');
  const $=id=>`document.getElementById(${JSON.stringify(id)})`;
  const hidden=()=>evaluate(`${$('feature-review')}.hidden`);
  const change=(id,value)=>evaluate(`${$(id)}.value=${JSON.stringify(value)};${$(id)}.dispatchEvent(new Event("input",{bubbles:true}))`);
  async function fill(outline,length,mode,name) {
    await change('feature-profile',await evaluate(`Array.from(${$('feature-profile')}.options).find(o=>JSON.parse(o.value).sketch_feature===${JSON.stringify('feature:'+outline)}).value`));
    await change('feature-length',length);await change('feature-mode',mode);await change('feature-name',name);
  }
  async function review() {
    const before=source();await evaluate(`${$('feature-create')}.requestSubmit()`);
    await until('!featureBusy && !document.getElementById("feature-review").hidden','Extrude review');assert.equal(source(),before);
    return evaluate(`${$('feature-effect')}.textContent`);
  }
  async function apply() {
    await evaluate('setStatus("applying");document.getElementById("feature-apply").click()');
    await until('!featureBusy && !documentMutationBusy && document.getElementById("status").textContent==="Applied verified feature edit."','Extrude apply');
    return logicalSource();
  }
  async function refuse(reason) {
    const before=[source(),await evaluate('JSON.stringify(documentHistoryState)')];
    await evaluate(`${$('feature-create')}.requestSubmit()`);
    await until('!featureBusy && document.getElementById("status").textContent.startsWith("Edit refused:")','Extrude refusal');
    assert.match(await evaluate(`${$('status')}.textContent`),reason);assert(await hidden());
    assert.deepEqual([source(),await evaluate('JSON.stringify(documentHistoryState)')],before);await evaluate('setStatus("ready")');
  }
  async function history(operation) {await evaluate(`${$(operation+'-btn')}.click()`);await until(`!documentMutationBusy && document.getElementById("status").textContent===${JSON.stringify(operation==='undo'?'Undid document edit':'Redid document edit')}`,'Extrude history');}
  const initial=logicalSource();
  assert.equal(await evaluate(`${$('feature-id')}.value`),'feature:extrude_1');

  await fill('block_mid','10 mm','join','Boss');await refuse(/no body yet/);
  await fill('block_low','mid_height','new_body','Block');
  assert.match(await review(),/length mid_height, new body\. Result: 18000\.000 mm³/);const block=await apply();
  assert.equal(await evaluate(`${$('feature-id')}.value`),'feature:extrude_2');
  await fill('block_mid','10 mm','join','Boss');
  assert.match(await review(),/join to Block: adds 4800\.000 mm³\. Result: 22800\.000 mm³/);await apply();
  await fill('bore_top','30 mm','cut','Bore');
  assert.match(await review(),/cut from Boss: removes 2309\.071 mm³\. Result: 20490\.929 mm³/);const bored=await apply();
  for(const file of ['sketches.json','parameters.json','semantic_refs.json'])assert.deepEqual(bored[file],initial[file]);
  const made=bored['features.json'].feature_nodes.filter(n=>n.id.startsWith('feature:extrude_')).map(n=>[n.id,n.definition.operation,n.definition.target_feature??null]);
  assert.deepEqual(made,[['feature:extrude_1','new_body',null],['feature:extrude_2','join','feature:extrude_1'],['feature:extrude_3','cut','feature:extrude_2']]);
  checks.push('native extrude makes a block, joins a boss and cuts a bore with their exact volumes');

  await history('undo');await history('undo');assert.deepEqual(logicalSource(),block);
  assert.equal(await evaluate(`${$('feature-id')}.value`),'feature:extrude_2');
  await fill('block_top','5 mm','cut','Miss');await refuse(/would not change the body/);
  await fill('block_top','5 mm','join','Apart');await refuse(/not one solid/);
  checks.push('native extrude refuses a cut that misses and a join that does not touch, without source or history changes');

  // From XY a cut runs up, so the bore of radius 8 passes the whole block at any height.
  await fill('bore_low','1 mm','cut_through','Through');assert(await evaluate(`${$('feature-length')}.disabled`));
  assert.match(await review(),/through all, cut from Block: removes 3015\.929 mm³\. Result: 14984\.071 mm³/);const through=await apply();
  const cut=through['features.json'].feature_nodes.find(n=>n.id==='feature:extrude_2').definition;
  assert.deepEqual([cut.extent,cut.operation,cut.length_expr??null],[{type:'through_all'},'cut',null]);
  await history('undo');assert.deepEqual(logicalSource(),block);await change('feature-mode','new_body');assert(!await evaluate(`${$('feature-length')}.disabled`));
  checks.push('native extrude cuts through all without a length');

  // From the plane at 40 mm down to the block, only possible the other way.
  const turn=way=>evaluate(`${$('feature-direction')}.value=${JSON.stringify(way)};${$('feature-direction')}.dispatchEvent(new Event("input",{bubbles:true}))`);
  await turn('reversed');await fill('block_top','25 mm','join','Hanging boss');
  assert.match(await review(),/length 25 mm, reversed, join to Block: adds 19500\.000 mm³\. Result: 37500\.000 mm³/);
  await turn('');assert(await hidden());await turn('reversed');await review();const hung=await apply();
  assert.deepEqual(hung['features.json'].feature_nodes.find(n=>n.id==='feature:extrude_2').definition.extent,{type:'reversed',length:{value_si:0.025}});
  await turn('');await history('undo');assert.deepEqual(logicalSource(),block);
  checks.push('native extrude joins a boss that runs the other way from its plane');

  // 25 mm to each side of the plane at 40 mm, so 15 mm to 65 mm.
  await turn('symmetric');await fill('block_top','25 mm','join','Both sides');
  assert.match(await review(),/length 25 mm to each side, join to Block: adds 39000\.000 mm³\. Result: 57000\.000 mm³/);
  const sided=await apply();
  assert.deepEqual(sided['features.json'].feature_nodes.find(n=>n.id==='feature:extrude_2').definition.extent,{type:'symmetric',length:{value_si:0.025}});
  await turn('');await history('undo');assert.deepEqual(logicalSource(),block);
  checks.push('native extrude joins a boss that runs to both sides of its plane');

  // 5 mm up from the plane at 40 mm and 25 mm down to the block.
  const back='getComputedStyle(document.getElementById("feature-back-length-label")).display!=="none"';
  assert(!await evaluate(back));await turn('two_sided');assert(await evaluate(back));
  await fill('block_top','5 mm','join','Two lengths');await change('feature-back-length','25 mm');
  assert.match(await review(),/length 5 mm and 25 mm the other way, join to Block: adds 23400\.000 mm³\. Result: 41400\.000 mm³/);
  const uneven=await apply();
  assert.deepEqual(uneven['features.json'].feature_nodes.find(n=>n.id==='feature:extrude_2').definition.extent,{type:'two_sided',length:{value_si:0.005},back_length:{value_si:0.025},back_length_expr:'25 mm'});
  await turn('');assert(!await evaluate(back));await history('undo');assert.deepEqual(logicalSource(),block);
  checks.push('native extrude joins a boss with a different length to each side of its plane');

  // From the plane at 15 mm, through the block below it and the boss above it.
  await fill('block_top','25 mm','join','Upper');await turn('reversed');await review();const tall=await apply();
  await turn('symmetric');await fill('bore_mid','1 mm','cut_through','Through both');
  assert.match(await review(),/through all to each side, cut from Upper: removes 3141\.593 mm³\. Result: 34358\.407 mm³/);
  const open=await apply();
  assert.deepEqual(open['features.json'].feature_nodes.find(n=>n.id==='feature:extrude_3').definition.extent,{type:'through_all_both_sides'});
  await turn('');await change('feature-mode','new_body');await history('undo');assert.deepEqual(logicalSource(),tall);await history('undo');assert.deepEqual(logicalSource(),block);
  checks.push('native extrude cuts through all to both sides of its plane');

  // Change a made extrusion from its row in the tree.
  const row=`document.querySelector('[data-feature-id="feature:extrude_1"] .extent-row')`;
  const field=(name,value)=>evaluate(`(()=>{const e=${row}.${name};e.type==="checkbox"?e.checked=${JSON.stringify(value)}:e.value=${JSON.stringify(value)};e.dispatchEvent(new Event("input",{bubbles:true}))})()`);
  const press=async()=>{await evaluate(`${row}.querySelector('button').click()`);await until('!featureBusy && !document.getElementById("feature-review").hidden','Extent review');return evaluate(`${$('feature-effect')}.textContent`);};
  const other=`querySelector('[data-extent="back_length_expr"]')`;
  assert.match(await evaluate(`${row}.textContent`),/Direction and extent: length mid_height/);
  assert(await evaluate(`${row}.${other}.parentElement.hidden`));
  assert.match(await press(),/length mid_height\. Result: no source change/);
  await field("querySelector('select')",'two_sided');assert(await hidden());await field(other,'4 mm');
  assert.match(await press(),/length mid_height and 4 mm the other way\. Result: 22800\.000 mm³/);
  const both=await apply();
  assert.deepEqual(both['features.json'].feature_nodes.find(n=>n.id==='feature:extrude_1').definition.extent.back_length,{value_si:0.004});
  assert.match(await evaluate(`${row}.textContent`),/length mid_height and 4 mm the other way/);
  await field(`querySelector('[data-extent="through_all"]')`,true);assert(await evaluate(`${row}.querySelector('[data-extent="length_expr"]').disabled`));
  await evaluate(`${row}.querySelector('button').click()`);
  await until('!featureBusy && document.getElementById("status").textContent.startsWith("Edit refused:")','Extent refusal');
  assert.match(await evaluate(`${$('status')}.textContent`),/through_all is for a cut/);assert.deepEqual(logicalSource(),both);
  await evaluate('setStatus("ready")');await history('undo');assert.deepEqual(logicalSource(),block);
  checks.push('a made extrusion can change its direction and extent, and refuses what its result does not allow');

  await fill('block_mid','10 mm','join','Boss');await review();await change('feature-mode','cut');assert(await hidden());
  await fill('block_mid','10 mm','join','Boss');await change('feature-id','feature:boss');await review();
  await evaluate(`${$('feature-cancel')}.click()`);assert(await hidden());assert.deepEqual(logicalSource(),block);
  assert.equal(await evaluate(`${$('feature-id')}.value`),'feature:boss');
  await history('undo');assert.deepEqual(logicalSource(),initial);await history('redo');assert.deepEqual(logicalSource(),block);
  assert.equal(await evaluate(`${$('feature-id')}.value`),'feature:boss');
  await change('feature-mode','new_body');await change('feature-id','feature:extrude_2');
  checks.push('changing the result invalidates an extrude review; a typed feature ID is kept and Undo/Redo is exact');
  return checks;
}
