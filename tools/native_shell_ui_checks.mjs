// ADR-120 actual product form and unchanged real IPC on Linux and Windows.
import assert from 'node:assert/strict';
import {cpSync, realpathSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

export async function checkNativeShell({evaluate,until,source,logicalSource,partPath}) {
  // 40 x 30 x 10 mm plate, 2 mm walls. Open top: 12000 - 36*26*8 = 4512 mm3.
  // Open top and +X side: 12000 - 38*26*8 = 4096 mm3.
  const checks=[], fixture=fileURLToPath(new URL('../examples/native_hole_stock.ocad.d',import.meta.url));
  assert.notEqual(realpathSync(partPath),realpathSync(fixture));
  await until('!documentMutationBusy && !featureBusy && !sketchBusy && !sketchCreateBusy && !holeControls.busy() && !revolveControls.busy() && !filletControls.busy() && !chamferControls.busy() && !shellControls.busy()','Prior fixture idle');
  cpSync(fixture,partPath,{recursive:true});
  await evaluate('globalThis.__shellLoaded=false;loadDocument(currentPath).then(()=>{globalThis.__shellLoaded=true;})');
  await until('globalThis.__shellLoaded && featureTree?.rows.some(r=>r.id==="feature:entry_plane") && document.querySelectorAll("#shell-faces input").length===6 && document.getElementById("status").textContent.startsWith("Loaded ")','Shell stock loaded');
  const $=id=>`document.getElementById(${JSON.stringify(id)})`;
  const text=id=>evaluate(`${$(id)}.textContent`);
  const hidden=()=>evaluate(`${$('shell-preview')}.hidden`);
  async function change(id,value,event='change') { await evaluate(`${$(id)}.value=${JSON.stringify(value)};${$(id)}.dispatchEvent(new Event(${JSON.stringify(event)},{bubbles:true}))`); }
  async function open(faces) { await evaluate(`for(const b of document.querySelectorAll('#shell-faces input'))if(b.checked!==${JSON.stringify(faces)}.includes(b.value))b.click()`); }
  async function choose(faces,thickness) { await open(faces);await change('shell-thickness',thickness,'input');await change('shell-name','Reviewed box','input'); }
  async function stable() { return {source:source(),history:await evaluate('JSON.stringify(documentHistoryState)')}; }
  async function review() {
    const before=source();await evaluate(`${$('shell-form')}.requestSubmit()`);
    await until('!shellControls.busy() && !document.getElementById("shell-preview").hidden','Shell review');assert.equal(source(),before);
  }
  async function history(operation) {await evaluate(`${$(operation+'-btn')}.click()`);await until(`!documentMutationBusy && document.getElementById("status").textContent===${JSON.stringify(operation==='undo'?'Undid document edit':'Redid document edit')}`,'Shell history');}
  async function create() {
    await evaluate(`${$('shell-apply')}.click()`);await until('!shellControls.busy() && !documentMutationBusy && document.getElementById("status").textContent==="Created verified shell."','Shell apply');
    return logicalSource();
  }
  const initial=logicalSource();

  assert.deepEqual(await evaluate('Array.from(document.querySelectorAll("#shell-faces label")).map(l=>l.textContent.trim())'),['Top','Bottom','+X side','-X side','+Y side','-Y side']);
  assert.match(await text('shell-info'),/40\.000000 × 30\.000000 × 10\.000000 mm/);
  await choose(['top'],'2 mm');await review();
  assert.match(await text('shell-effect'),/walls 2\.000000 mm \(2 mm\), open: Top\. The hollow is 36\.000000 × 26\.000000 × 8\.000000 mm\. Removes 7488\.000000 mm³, leaving 4512\.000000 mm³/);
  await evaluate(`${$('shell-cancel')}.click()`);assert(await hidden());assert.deepEqual(logicalSource(),initial);
  checks.push('native shell form lists six open faces; the 2 mm review leaves 4512 mm3 and stays read-only');

  await choose(['top','+x'],'seat_depth / 2');await review();assert.match(await text('shell-effect'),/open: Top, \+X side.*leaving 4096\.000000 mm³/);
  const now=await create();
  assert.deepEqual(now['sketches.json'],initial['sketches.json']);assert.deepEqual(now['parameters.json'],initial['parameters.json']);
  assert.deepEqual(now['features.json'].feature_nodes.filter(n=>n.id!=='feature:shell_1'),initial['features.json'].feature_nodes);
  const node=now['features.json'].feature_nodes.find(n=>n.id==='feature:shell_1').definition;
  assert.equal(node.type,'shell');assert.equal(node.thickness_expr,'seat_depth / 2');
  const roles=node.open_face_refs.map(id=>now['semantic_refs.json'].semantic_refs.find(r=>r.ref_id===id).semantic.role);
  assert.deepEqual(roles,['top','+x']);
  assert(await evaluate(`${$('shell-review')}.disabled`));assert.match(await text('shell-info'),/^Needs a plain upright box/);
  await history('undo');assert.deepEqual(logicalSource(),initial);await history('redo');assert.deepEqual(logicalSource(),now);await history('undo');
  checks.push('native Create appends one shell with a live thickness and semantic face references and supports canonical Undo/Redo');

  await open([]);assert(await evaluate(`${$('shell-review')}.disabled`));
  for(const thickness of ['2','2 deg','seat_angle','0 mm','-1 mm','0.3 mm','15 mm']) {
    await choose(['top'],thickness);const before=await stable();
    await evaluate(`${$('shell-form')}.requestSubmit()`);await until('!shellControls.busy() && document.getElementById("status").textContent.startsWith("Shell refused:")','Native shell refusal');
    assert.deepEqual(await stable(),before);assert(await hidden());await evaluate('setStatus("ready")');
  }
  checks.push('native no open face, unitless, wrong-kind, zero, negative, unmeshable and oversized walls refuse without source or history changes');

  for(const act of [()=>change('shell-name','Changed name','input'),()=>change('shell-thickness','1 mm','input'),()=>open(['bottom']),()=>change('sketch-span','300')]) {
    await choose(['top'],'2 mm');await review();await act();assert(await hidden());
  }
  await choose(['top'],'2 mm');
  await evaluate(`${$('shell-form')}.requestSubmit();document.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape",bubbles:true}))`);
  await until('!shellControls.busy()','Late shell review after Escape');assert(await hidden());assert.deepEqual(logicalSource(),initial);
  checks.push('native field, face and view changes and Escape invalidate a shell review, including one still in flight');
  return checks;
}
