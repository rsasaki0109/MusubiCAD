// ADR-117/ADR-118 actual product forms and unchanged real IPC on Linux and Windows.
import assert from 'node:assert/strict';
import {cpSync, realpathSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

export async function checkNativeEdges({evaluate,until,source,logicalSource,partPath,kind}) {
  // Removed volumes in mm3 for the 40 x 30 x 10 mm plate: 30 mm of edge at 2 mm,
  // and the 140 mm top outline at 3 mm.
  //   fillet:  30*2^2*(1-pi/4), 140*3^2*(1-pi/4) - 4*3^3*(5/3-pi/2)
  //   chamfer: 30*2^2/2,        140*3^2/2        - 4*3^3/3
  // One 10 mm vertical edge at 5 mm removes 250*(1-pi/4) or 125.
  const {size,edge,rest,outline,corner}={
    fillet:{size:'radius',edge:'25.752220',rest:'11974.247780',outline:'260.044317',corner:'53.650459'},
    chamfer:{size:'distance',edge:'60.000000',rest:'11940.000000',outline:'594.000000',corner:'125.000000'},
  }[kind], title=kind[0].toUpperCase()+kind.slice(1);
  const checks=[], fixture=fileURLToPath(new URL('../examples/native_hole_stock.ocad.d',import.meta.url));
  assert.notEqual(realpathSync(partPath),realpathSync(fixture));
  await until(`!documentMutationBusy && !featureBusy && !sketchBusy && !sketchCreateBusy && !holeControls.busy() && !revolveControls.busy() && !filletControls.busy() && !chamferControls.busy()`,'Prior fixture idle');
  cpSync(fixture,partPath,{recursive:true});
  await evaluate('globalThis.__filletLoaded=false;loadDocument(currentPath).then(()=>{globalThis.__filletLoaded=true;})');
  await until(`globalThis.__filletLoaded && featureTree?.rows.some(r=>r.id==="feature:entry_plane") && !document.getElementById("${kind}-review").disabled && document.getElementById("status").textContent.startsWith("Loaded ")`,'Fillet stock loaded');
  const $=id=>`document.getElementById(${JSON.stringify(id)})`;
  const text=id=>evaluate(`${$(id)}.textContent`);
  async function change(id,value,event='change') { await evaluate(`${$(id)}.value=${JSON.stringify(value)};${$(id)}.dispatchEvent(new Event(${JSON.stringify(event)},{bubbles:true}))`); }
  async function stable() { return {source:source(),history:await evaluate('JSON.stringify(documentHistoryState)')}; }
  const options=()=>evaluate(`Array.from(${$(`${kind}-edges`)}.options).map(o=>o.textContent)`);
  const initial=logicalSource();
  async function choose(edges,radius) {
    await change(`${kind}-edges`,edges);assert.equal(await evaluate(`${$(`${kind}-edges`)}.value`),edges);
    await change(`${kind}-${size}`,radius,'input');await change(`${kind}-name`,'Reviewed rounding','input');
  }
  async function review() {
    const before=source();await evaluate(`${$(`${kind}-form`)}.requestSubmit()`);
    await until(`!${kind}Controls.busy() && !document.getElementById("${kind}-preview").hidden`,'Fillet review');assert.equal(source(),before);
  }
  async function history(operation) {await evaluate(`${$(operation+'-btn')}.click()`);await until(`!documentMutationBusy && document.getElementById("status").textContent===${JSON.stringify(operation==='undo'?'Undid document edit':'Redid document edit')}`,'Fillet history');}
  async function create() {
    await evaluate(`${$(`${kind}-apply`)}.click()`);await until(`!${kind}Controls.busy() && !documentMutationBusy && document.getElementById("status").textContent==="Created verified ${kind}."`,'Fillet apply');
    return logicalSource();
  }

  assert.deepEqual(await options(),['Top edge, +X side','Top edge, -X side','Top edge, +Y side','Top edge, -Y side',
    'Vertical edge, +X +Y corner','Vertical edge, -X +Y corner','Vertical edge, +X -Y corner','Vertical edge, -X -Y corner',
    'All edges of the top face','All edges of the bottom face','All edges of the +X side face','All edges of the -X side face','All edges of the +Y side face','All edges of the -Y side face']);
  await choose('edge:+x','2 mm');assert.match(await text(`${kind}-info`),/Length 30\.000000 mm, centre \(40\.000000, 15\.000000, 10\.000000\) mm.*below 10\.000000 mm/);
  await review();
  assert.match(await text(`${kind}-effect`),new RegExp(`Top edge, \\+X side, ${size} 2\\.000000 mm \\(2 mm\\)\\. Removes ${edge} mm³, leaving ${rest} mm³`));
  await evaluate(`${$(`${kind}-cancel`)}.click()`);assert(await evaluate(`${$(`${kind}-preview`)}.hidden`));assert.deepEqual(logicalSource(),initial);
  checks.push(`native ${kind} edge choices show backend lengths and limits; the 2 mm review removes ${edge} mm3 and stays read-only`);

  await choose('edge:+x','seat_depth / 2');await review();
  const now=await create();
  assert.deepEqual(now['sketches.json'],initial['sketches.json']);assert.deepEqual(now['parameters.json'],initial['parameters.json']);
  assert.deepEqual(now['features.json'].feature_nodes.filter(n=>n.id!==`feature:${kind}_1`),initial['features.json'].feature_nodes);
  const node=now['features.json'].feature_nodes.find(n=>n.id===`feature:${kind}_1`).definition;
  assert.equal(node.type,kind);assert.equal(node[`${size}_expr`],'seat_depth / 2');
  const reference=now['semantic_refs.json'].semantic_refs.find(r=>r.ref_id===node.edge_ref);
  assert.equal(reference.semantic.role,'top@+x');assert.equal(reference.geometric_fingerprint??null,null);
  assert(!(await options()).includes('Top edge, +X side'));assert((await options()).includes('Top edge, -X side'));
  await history('undo');assert.deepEqual(logicalSource(),initial);await history('redo');assert.deepEqual(logicalSource(),now);await history('undo');
  checks.push(`native Create appends one ${kind} with a live ${size} and a semantic edge reference, refreshes the choices and supports canonical Undo/Redo`);

  await choose('corner:-x+y','5 mm');assert.match(await text(`${kind}-info`),/^Length 10\.000000 mm, centre \(0\.000000, 30\.000000, 5\.000000\) mm.*below 30\.000000 mm/);
  await review();assert.match(await text(`${kind}-effect`),new RegExp(`Vertical edge, -X \\+Y corner, ${size} 5\\.000000 mm.*Removes ${corner} mm³`));
  await create();assert(!(await options()).includes('Vertical edge, -X +Y corner'));assert((await options()).includes('Vertical edge, +X +Y corner'));
  await history('undo');assert.deepEqual(logicalSource(),initial);
  checks.push(`native vertical-corner ${kind} removes ${corner} mm3 and Undo restores the source`);

  await choose('face:top','3 mm');await review();
  assert.match(await text(`${kind}-effect`),new RegExp(`All edges of the top face.*Removes ${outline} mm³`));
  await create();await history('undo');assert.deepEqual(logicalSource(),initial);
  checks.push(`native whole-face ${kind} matches the mitred perimeter volume and Undo restores the source`);

  for(const radius of ['2','2 deg','seat_angle','0 mm','-1 mm','10 mm']) {
    await choose('edge:+x',radius);const before=await stable();
    await evaluate(`${$(`${kind}-form`)}.requestSubmit()`);await until(`!${kind}Controls.busy() && document.getElementById("status").textContent.startsWith("${title} refused:")`,'Native fillet refusal');
    assert.deepEqual(await stable(),before);assert(await evaluate(`${$(`${kind}-preview`)}.hidden`));
    await evaluate('setStatus("ready")');
  }
  checks.push('native unitless, wrong-kind, zero, negative and oversized sizes refuse without source or history changes');

  for(const [id,value,event] of [[`${kind}-name`,'Changed name','input'],[`${kind}-${size}`,'1 mm','input'],[`${kind}-edges`,'edge:-y','change'],['sketch-span','300','change']]) {
    await choose('edge:+x','2 mm');await review();await change(id,value,event);assert(await evaluate(`${$(`${kind}-preview`)}.hidden`),id);
  }
  await choose('edge:+x','2 mm');
  await evaluate(`${$(`${kind}-form`)}.requestSubmit();document.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape",bubbles:true}))`);
  await until(`!${kind}Controls.busy()`,'Late fillet review after Escape');assert(await evaluate(`${$(`${kind}-preview`)}.hidden`));assert.deepEqual(logicalSource(),initial);
  checks.push(`native field, edge and view changes and Escape invalidate a ${kind} review, including one still in flight`);
  return checks;
}
