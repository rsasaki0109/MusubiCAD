// ADR-117 actual product forms and unchanged real IPC on Linux and Windows.
import assert from 'node:assert/strict';
import {cpSync, realpathSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

export async function checkNativeFillets({evaluate,until,source,logicalSource,partPath}) {
  const checks=[], fixture=fileURLToPath(new URL('../examples/native_hole_stock.ocad.d',import.meta.url));
  assert.notEqual(realpathSync(partPath),realpathSync(fixture));
  await until('!documentMutationBusy && !featureBusy && !sketchBusy && !sketchCreateBusy && !holeControls.busy() && !revolveControls.busy() && !filletControls.busy()','Prior fixture idle');
  cpSync(fixture,partPath,{recursive:true});
  await evaluate('globalThis.__filletLoaded=false;loadDocument(currentPath).then(()=>{globalThis.__filletLoaded=true;})');
  await until('globalThis.__filletLoaded && featureTree?.rows.some(r=>r.id==="feature:entry_plane") && !document.getElementById("fillet-review").disabled && document.getElementById("status").textContent.startsWith("Loaded ")','Fillet stock loaded');
  const $=id=>`document.getElementById(${JSON.stringify(id)})`;
  const text=id=>evaluate(`${$(id)}.textContent`);
  async function change(id,value,event='change') { await evaluate(`${$(id)}.value=${JSON.stringify(value)};${$(id)}.dispatchEvent(new Event(${JSON.stringify(event)},{bubbles:true}))`); }
  async function stable() { return {source:source(),history:await evaluate('JSON.stringify(documentHistoryState)')}; }
  const options=()=>evaluate(`Array.from(${$('fillet-edges')}.options).map(o=>o.textContent)`);
  const initial=logicalSource();
  async function choose(edges,radius) {
    await change('fillet-edges',edges);assert.equal(await evaluate(`${$('fillet-edges')}.value`),edges);
    await change('fillet-radius',radius,'input');await change('fillet-name','Reviewed rounding','input');
  }
  async function review() {
    const before=source();await evaluate(`${$('fillet-form')}.requestSubmit()`);
    await until('!filletControls.busy() && !document.getElementById("fillet-preview").hidden','Fillet review');assert.equal(source(),before);
  }
  async function history(operation) {await evaluate(`${$(operation+'-btn')}.click()`);await until(`!documentMutationBusy && document.getElementById("status").textContent===${JSON.stringify(operation==='undo'?'Undid document edit':'Redid document edit')}`,'Fillet history');}
  async function create() {
    await evaluate(`${$('fillet-apply')}.click()`);await until('!filletControls.busy() && !documentMutationBusy && document.getElementById("status").textContent==="Created verified fillet."','Fillet apply');
    return logicalSource();
  }

  assert.deepEqual(await options(),['Top edge, +X side','Top edge, -X side','Top edge, +Y side','Top edge, -Y side',
    'All edges of the top face','All edges of the bottom face','All edges of the +X side face','All edges of the -X side face','All edges of the +Y side face','All edges of the -Y side face']);
  await choose('edge:+x','2 mm');assert.match(await text('fillet-info'),/Length 30\.000000 mm, centre \(40\.000000, 15\.000000, 10\.000000\) mm.*below 10\.000000 mm/);
  await review();
  // (1 - pi/4) * 2^2 * 30 = 25.752220 mm3 of the 12000 mm3 plate.
  assert.match(await text('fillet-effect'),/Top edge, \+X side, radius 2\.000000 mm \(2 mm\)\. Removes 25\.752220 mm³, leaving 11974\.247780 mm³/);
  await evaluate(`${$('fillet-cancel')}.click()`);assert(await evaluate(`${$('fillet-preview')}.hidden`));assert.deepEqual(logicalSource(),initial);
  checks.push('native fillet edge choices show backend lengths and limits; the 2 mm review matches (1-pi/4)*120 mm3 and stays read-only');

  await choose('edge:+x','seat_depth / 2');await review();
  const now=await create();
  assert.deepEqual(now['sketches.json'],initial['sketches.json']);assert.deepEqual(now['parameters.json'],initial['parameters.json']);
  assert.deepEqual(now['features.json'].feature_nodes.filter(n=>n.id!=='feature:fillet_1'),initial['features.json'].feature_nodes);
  const node=now['features.json'].feature_nodes.find(n=>n.id==='feature:fillet_1').definition;
  assert.equal(node.type,'fillet');assert.equal(node.radius_expr,'seat_depth / 2');
  const reference=now['semantic_refs.json'].semantic_refs.find(r=>r.ref_id===node.edge_ref);
  assert.equal(reference.semantic.role,'top@+x');assert.equal(reference.geometric_fingerprint??null,null);
  assert(!(await options()).includes('Top edge, +X side'));assert((await options()).includes('Top edge, -X side'));
  await history('undo');assert.deepEqual(logicalSource(),initial);await history('redo');assert.deepEqual(logicalSource(),now);await history('undo');
  checks.push('native Create appends one fillet with a live radius and a semantic edge reference, refreshes the choices and supports canonical Undo/Redo');

  await choose('face:top','3 mm');await review();
  // 140*9*(1-pi/4) - 4*27*(5/3-pi/2) = 260.044317 mm3.
  assert.match(await text('fillet-effect'),/All edges of the top face.*Removes 260\.044317 mm³/);
  await create();await history('undo');assert.deepEqual(logicalSource(),initial);
  checks.push('native whole-face fillet matches the mitred perimeter volume and Undo restores the source');

  for(const radius of ['2','2 deg','seat_angle','0 mm','-1 mm','10 mm']) {
    await choose('edge:+x',radius);const before=await stable();
    await evaluate(`${$('fillet-form')}.requestSubmit()`);await until('!filletControls.busy() && document.getElementById("status").textContent.startsWith("Fillet refused:")','Native fillet refusal');
    assert.deepEqual(await stable(),before);assert(await evaluate(`${$('fillet-preview')}.hidden`));
    await evaluate('setStatus("ready")');
  }
  checks.push('native unitless, wrong-kind, zero, negative and oversized radii refuse without source or history changes');

  for(const [id,value,event] of [['fillet-name','Changed name','input'],['fillet-radius','1 mm','input'],['fillet-edges','edge:-y','change'],['sketch-span','300','change']]) {
    await choose('edge:+x','2 mm');await review();await change(id,value,event);assert(await evaluate(`${$('fillet-preview')}.hidden`),id);
  }
  await choose('edge:+x','2 mm');
  await evaluate(`${$('fillet-form')}.requestSubmit();document.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape",bubbles:true}))`);
  await until('!filletControls.busy()','Late fillet review after Escape');assert(await evaluate(`${$('fillet-preview')}.hidden`));assert.deepEqual(logicalSource(),initial);
  checks.push('native field, edge and view changes and Escape invalidate a fillet review, including one still in flight');
  return checks;
}
