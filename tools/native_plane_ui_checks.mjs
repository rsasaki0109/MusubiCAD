// ADR-124 actual product form and unchanged real IPC on Linux and Windows.
import assert from 'node:assert/strict';
import {cpSync, realpathSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

export async function checkNativePlane({evaluate,until,source,logicalSource,partPath}) {
  const checks=[], fixture=fileURLToPath(new URL('../examples/native_loft_sections.ocad.d',import.meta.url));
  assert.notEqual(realpathSync(partPath),realpathSync(fixture));
  await until('!documentMutationBusy && !featureBusy && !sketchBusy && !sketchCreateBusy && !holeControls.busy() && !revolveControls.busy() && !filletControls.busy() && !chamferControls.busy() && !shellControls.busy() && !patternControls.busy() && !loftControls.busy() && !planeControls.busy()','Prior fixture idle');
  cpSync(fixture,partPath,{recursive:true});
  await evaluate('globalThis.__planeLoaded=false;loadDocument(currentPath).then(()=>{globalThis.__planeLoaded=true;})');
  await until('globalThis.__planeLoaded && featureTree?.rows.some(r=>r.id==="feature:bore_top") && document.querySelectorAll("#plane-base option").length===5 && document.getElementById("status").textContent.startsWith("Loaded ")','Plane fixture loaded');
  const $=id=>`document.getElementById(${JSON.stringify(id)})`;
  const text=id=>evaluate(`${$(id)}.textContent`);
  const hidden=()=>evaluate(`${$('plane-preview')}.hidden`);
  async function change(id,value,event='change') { await evaluate(`${$(id)}.value=${JSON.stringify(value)};${$(id)}.dispatchEvent(new Event(${JSON.stringify(event)},{bubbles:true}))`); }
  async function fill(base,offset,name='Upper plane') { await change('plane-base',JSON.stringify(base));await change('plane-offset',offset,'input');await change('plane-name',name,'input'); }
  async function review() {
    const before=source();await evaluate(`${$('plane-form')}.requestSubmit()`);
    await until('!planeControls.busy() && !document.getElementById("plane-preview").hidden','Plane review');assert.equal(source(),before);
  }
  async function history(operation) {await evaluate(`${$(operation+'-btn')}.click()`);await until(`!documentMutationBusy && document.getElementById("status").textContent===${JSON.stringify(operation==='undo'?'Undid document edit':'Redid document edit')}`,'Plane history');}
  async function click(x,y) {
    await evaluate(`(()=>{const c=document.getElementById("sketch-canvas"),p=c.createSVGPoint();p.x=${x};p.y=${-y};const v=p.matrixTransform(c.getScreenCTM());c.dispatchEvent(new MouseEvent("click",{bubbles:true,clientX:v.x,clientY:v.y}));})()`);
  }
  const initial=logicalSource();

  await fill({plane:'XZ'},'-15 mm');await review();
  assert.match(await text('plane-effect'),/origin 0\.000000, 15\.000000, 0\.000000 mm, facing 0\.000, -1\.000, 0\.000\. Offset -15\.000000 mm/);
  await evaluate(`${$('plane-cancel')}.click()`);assert(await hidden());assert.deepEqual(logicalSource(),initial);
  checks.push('native plane review states the place and direction of a negative offset and stays read-only');

  await fill({datum_plane:'feature:top_plane'},'mid_height');await review();
  assert.match(await text('plane-effect'),/origin 0\.000000, 0\.000000, 55\.000000 mm, facing 0\.000, 0\.000, 1\.000/);
  await evaluate(`${$('plane-apply')}.click()`);await until('!planeControls.busy() && !documentMutationBusy && document.getElementById("status").textContent==="Created verified plane."','Plane apply');
  const made=logicalSource(), node=made['features.json'].feature_nodes.find(n=>n.id==='feature:plane_1').definition;
  for(const file of ['sketches.json','parameters.json','semantic_refs.json'])assert.deepEqual(made[file],initial[file]);
  assert.deepEqual(made['features.json'].feature_nodes.filter(n=>n.id!=='feature:plane_1'),initial['features.json'].feature_nodes);
  assert.deepEqual(node.base,{type:'datum_plane',feature_id:'feature:top_plane'});assert.equal(node.offset_expr,'mid_height');
  await history('undo');assert.deepEqual(logicalSource(),initial);await history('redo');assert.deepEqual(logicalSource(),made);
  checks.push('native Create appends one live offset plane and supports canonical Undo/Redo');

  // The new plane must be usable by the forms that need it: draw on it, then loft to it.
  await change('sketch-new-plane','datum:feature:plane_1');await evaluate(`${$('sketch-new-form')}.requestSubmit()`);
  await until('!sketchCreateBusy && !document.getElementById("sketch-new-preview").hidden','Sketch review on new plane');
  assert.match(await text('sketch-new-effect'),/origin 0\.000, 0\.000, 55\.000 mm/);
  await evaluate(`${$('sketch-new-apply')}.click()`);await until('!sketchCreateBusy && !documentMutationBusy && document.getElementById("status").textContent==="Created verified sketch."','Sketch on new plane');
  await change('sketch-span','120');await change('sketch-tool','circle');await click(0,0);await click(9,0);
  await evaluate(`${$('sketch-form')}.requestSubmit()`);await until('!sketchBusy && !document.getElementById("sketch-review").hidden','Circle review');
  await evaluate(`${$('sketch-apply')}.click()`);await until('!sketchBusy && !documentMutationBusy && document.getElementById("status").textContent==="Applied verified sketch edit."','Circle apply');
  const added=JSON.parse(await evaluate('Array.from(document.querySelectorAll("#loft-choice option")).map(o=>o.value).find(v=>v.includes("sketch:new_1"))'));
  for(const section of [['feature:bore_low','sketch:bore_low/profile:outer'],added]){await change('loft-choice',JSON.stringify(section));await evaluate(`${$('loft-add')}.click()`);}
  await evaluate(`${$('loft-form')}.requestSubmit()`);await until('!loftControls.busy() && !document.getElementById("loft-preview").hidden','Loft to new plane');
  // Cone frustum: 55 pi / 3 (8^2 + 8 r + r^2) mm3, with the drawn radius on the pixel grid.
  const radius=JSON.parse(await evaluate('JSON.stringify(loftControls && Array.from(document.querySelectorAll("#loft-sections li")).at(-1).textContent)')).match(/radius ([\d.]+) mm, at 55\.000000 mm/);
  assert(radius,'drawn circle lies on the new plane');const r=Number(radius[1]);assert(Math.abs(r-9)<.5);
  const volume=Number((await text('loft-effect')).match(/Volume becomes ([\d.]+) mm³/)[1]);
  assert(Math.abs(volume-55*Math.PI/3*(64+8*r+r*r))<.05,String(volume));
  await evaluate(`${$('loft-cancel')}.click()`);
  while(await evaluate('document.querySelectorAll("#loft-sections li").length'))await evaluate('document.querySelector("#loft-sections [aria-label^=Remove]").click()');
  for(let i=0;i<3;i++)await history('undo');assert.deepEqual(logicalSource(),initial);
  checks.push('native sketch drawn on the new plane can be lofted, with the exact frustum volume');

  await fill({plane:'XY'},'0 mm');const before=source(),old=await evaluate('JSON.stringify(documentHistoryState)');
  await evaluate(`${$('plane-form')}.requestSubmit()`);await until('!planeControls.busy() && document.getElementById("status").textContent.startsWith("Plane refused:")','Native plane refusal');
  assert.match(await text('status'),/must not be zero/);assert.equal(source(),before);assert.equal(await evaluate('JSON.stringify(documentHistoryState)'),old);assert(await hidden());await evaluate('setStatus("ready")');
  for(const [id,value,event] of [['plane-base',JSON.stringify({plane:'YZ'}),'change'],['plane-offset','30 mm','input'],['plane-name','Other','input'],['sketch-span','300','change']]) {
    await fill({plane:'XY'},'20 mm');await review();await change(id,value,event);assert(await hidden(),id);
  }
  await fill({plane:'XY'},'20 mm');
  await evaluate(`${$('plane-form')}.requestSubmit();document.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape",bubbles:true}))`);
  await until('!planeControls.busy()','Late plane review after Escape');assert(await hidden());assert.deepEqual(logicalSource(),initial);
  checks.push('native zero offset refuses; field and view changes and Escape invalidate a plane review, including one still in flight');
  return checks;
}
