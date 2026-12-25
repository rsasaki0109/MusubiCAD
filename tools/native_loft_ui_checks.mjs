// ADR-123 actual product form and unchanged real IPC on Linux and Windows.
import assert from 'node:assert/strict';
import {cpSync, realpathSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

export async function checkNativeLoft({evaluate,until,source,logicalSource,partPath}) {
  // Block outlines 40x30, 24x20 and 30x26 mm at z = 0, 15 and 40 mm; bore radii 8, 5 and 7 mm.
  // Straight lower half: 15/6 (1200 + 4*32*25 + 480) = 12200 mm3; bore: 5 pi (64 + 40 + 25) = 2026.327 mm3.
  const checks=[], fixture=fileURLToPath(new URL('../examples/native_loft_sections.ocad.d',import.meta.url));
  assert.notEqual(realpathSync(partPath),realpathSync(fixture));
  await until('!documentMutationBusy && !featureBusy && !sketchBusy && !sketchCreateBusy && !holeControls.busy() && !revolveControls.busy() && !filletControls.busy() && !chamferControls.busy() && !shellControls.busy() && !patternControls.busy() && !loftControls.busy()','Prior fixture idle');
  cpSync(fixture,partPath,{recursive:true});
  await evaluate('globalThis.__loftLoaded=false;loadDocument(currentPath).then(()=>{globalThis.__loftLoaded=true;})');
  await until('globalThis.__loftLoaded && featureTree?.rows.some(r=>r.id==="feature:bore_top") && document.querySelectorAll("#loft-choice option").length===6 && document.getElementById("status").textContent.startsWith("Loaded ")','Loft sections loaded');
  const $=id=>`document.getElementById(${JSON.stringify(id)})`;
  const text=id=>evaluate(`${$(id)}.textContent`);
  const hidden=()=>evaluate(`${$('loft-preview')}.hidden`);
  const options=()=>evaluate('document.querySelectorAll("#loft-choice option").length');
  const names=()=>evaluate('Array.from(document.querySelectorAll("#loft-sections li")).map(l=>l.firstChild.textContent.split(" (")[0])');
  async function change(id,value,event='change') { await evaluate(`${$(id)}.value=${JSON.stringify(value)};${$(id)}.dispatchEvent(new Event(${JSON.stringify(event)},{bubbles:true}))`); }
  async function choose(ids,mode) {
    await evaluate('while(document.querySelector("#loft-sections [aria-label^=Remove]"))document.querySelector("#loft-sections [aria-label^=Remove]").click()');
    for(const id of ids){await change('loft-choice',JSON.stringify([`feature:${id}`,`sketch:${id}/profile:outer`]));await evaluate(`${$('loft-add')}.click()`);}
    await change('loft-mode',mode);await change('loft-name','Reviewed block','input');
  }
  async function stable() { return {source:source(),history:await evaluate('JSON.stringify(documentHistoryState)')}; }
  async function review() {
    const before=source();await evaluate(`${$('loft-form')}.requestSubmit()`);
    await until('!loftControls.busy() && !document.getElementById("loft-preview").hidden','Loft review');assert.equal(source(),before);
  }
  async function history(operation) {await evaluate(`${$(operation+'-btn')}.click()`);await until(`!documentMutationBusy && document.getElementById("status").textContent===${JSON.stringify(operation==='undo'?'Undid document edit':'Redid document edit')}`,'Loft history');}
  async function create() {
    await evaluate(`${$('loft-apply')}.click()`);await until('!loftControls.busy() && !documentMutationBusy && document.getElementById("status").textContent==="Created verified loft."','Loft apply');
    return logicalSource();
  }
  const initial=logicalSource();

  await choose(['block_low','block_mid'],'new_body');
  assert.equal(await options(),1,'only the matching third outline is left');
  await review();
  assert.match(await text('loft-effect'),/Block bottom → Block middle\. The loft has 12200\.000000 mm³\. Volume becomes 12200\.000000 mm³/);
  await evaluate(`${$('loft-cancel')}.click()`);assert(await hidden());assert.deepEqual(logicalSource(),initial);
  checks.push('native loft form offers matching outlines only; the straight review gives 12200 mm3 and stays read-only');

  await choose(['block_low','block_top','block_mid'],'new_body');
  await evaluate('document.querySelector("#loft-sections [aria-label=\'Move Block middle up\']").click()');
  assert.deepEqual(await names(),['Block bottom','Block middle','Block top']);
  await review();assert.match(await text('loft-effect'),/Volume becomes 24038\.460776 mm³/);
  const block=await create();
  for(const file of ['sketches.json','parameters.json','semantic_refs.json'])assert.deepEqual(block[file],initial[file]);
  const node=id=>block['features.json'].feature_nodes.find(n=>n.id===id)?.definition;
  assert.deepEqual(block['features.json'].feature_nodes.filter(n=>n.id!=='feature:loft_1'),initial['features.json'].feature_nodes);
  assert.equal(node('feature:loft_1').operation,'new_body');
  assert.deepEqual(node('feature:loft_1').sections.map(s=>s.sketch_feature),['feature:block_low','feature:block_mid','feature:block_top']);
  await history('undo');assert.deepEqual(logicalSource(),initial);await history('redo');assert.deepEqual(logicalSource(),block);
  await choose(['bore_low','bore_mid'],'cut');await review();
  assert.match(await text('loft-effect'),/Removes 2026\.327\d* mm³ from Reviewed block/);
  const cut=(await create())['features.json'].feature_nodes.find(n=>n.id==='feature:loft_2').definition;
  assert.equal(cut.operation,'cut');assert.equal(cut.target_feature,'feature:loft_1');
  await history('undo');await history('undo');assert.deepEqual(logicalSource(),initial);
  checks.push('native Create makes a reordered smooth block, cuts a bore from it and supports canonical Undo/Redo');

  await choose(['block_low'],'new_body');assert(await evaluate(`${$('loft-review')}.disabled`));
  await choose(['block_low','block_top','block_mid'],'new_body');const before=await stable();
  await evaluate(`${$('loft-form')}.requestSubmit()`);await until('!loftControls.busy() && document.getElementById("status").textContent.startsWith("Loft refused:")','Native loft refusal');
  assert.match(await text('status'),/in order/);assert.deepEqual(await stable(),before);assert(await hidden());await evaluate('setStatus("ready")');
  checks.push('native single and misordered sections refuse without source or history changes');

  for(const act of [()=>change('loft-name','Changed name','input'),()=>evaluate('document.querySelector("#loft-sections [aria-label^=Remove]").click()'),()=>evaluate(`${$('loft-add')}.click()`),()=>change('sketch-span','300')]) {
    await choose(['block_low','block_mid'],'new_body');await review();await act();assert(await hidden());
  }
  await choose(['block_low','block_mid'],'new_body');
  await evaluate(`${$('loft-form')}.requestSubmit();document.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape",bubbles:true}))`);
  await until('!loftControls.busy()','Late loft review after Escape');assert(await hidden());assert.deepEqual(logicalSource(),initial);
  checks.push('native section, field and view changes and Escape invalidate a loft review, including one still in flight');
  return checks;
}
