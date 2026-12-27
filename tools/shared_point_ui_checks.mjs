// ADR-127 actual product canvas and unchanged real IPC on Linux and Windows:
// a pipe path drawn with clicks only, then swept.
import assert from 'node:assert/strict';
import {cpSync, realpathSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

export async function checkSharedPoints({evaluate,until,source,logicalSource,partPath}) {
  const checks=[], fixture=fileURLToPath(new URL('../examples/native_sweep_sketches.ocad.d',import.meta.url));
  assert.notEqual(realpathSync(partPath),realpathSync(fixture));
  await until('!documentMutationBusy && !featureBusy && !sketchBusy && !sketchCreateBusy && !planeControls.busy() && !sweepControls.busy()','Prior fixture idle');
  cpSync(fixture,partPath,{recursive:true});
  await evaluate('globalThis.__sharedLoaded=false;loadDocument(currentPath).then(()=>{globalThis.__sharedLoaded=true;})');
  await until('globalThis.__sharedLoaded && featureTree?.rows.some(r=>r.id==="feature:corner") && !document.getElementById("sketch-new-review").disabled && document.getElementById("status").textContent.startsWith("Loaded ")','Path fixture loaded');
  const $=id=>`document.getElementById(${JSON.stringify(id)})`;
  const status=()=>evaluate(`${$('status')}.textContent`);
  async function change(id,value) { await evaluate(`${$(id)}.value=${JSON.stringify(value)};${$(id)}.dispatchEvent(new Event("change",{bubbles:true}))`); }
  async function pointer(x,y,type='click') {
    await evaluate(`(()=>{const c=document.getElementById("sketch-canvas"),p=c.createSVGPoint();p.x=${x};p.y=${-y};const v=p.matrixTransform(c.getScreenCTM());c.dispatchEvent(new ${type==='click'?'MouseEvent':'PointerEvent'}(${JSON.stringify(type)},{bubbles:true,clientX:v.x,clientY:v.y}));})()`);
  }
  async function apply() {
    const before=source();await evaluate(`${$('sketch-form')}.requestSubmit()`);
    await until('!sketchBusy && !document.getElementById("sketch-review").hidden','Drawing review');assert.equal(source(),before);
    await evaluate(`${$('sketch-apply')}.click()`);
    await until('!sketchBusy && !documentMutationBusy && document.getElementById("status").textContent==="Applied verified sketch edit."','Drawing apply');
  }
  const ids=await evaluate('({sketch:sketchCreationState.suggested_sketch_id,feature:sketchCreationState.suggested_feature_id})');
  await evaluate(`${$('sketch-new-name')}.value="Drawn path";${$('sketch-new-plane')}.value=Array.from(${$('sketch-new-plane')}.options).find(o=>o.textContent==="XZ").value;${$('sketch-new-form')}.requestSubmit()`);
  await until('!sketchCreateBusy && !document.getElementById("sketch-new-preview").hidden','Path sketch review');
  await evaluate(`${$('sketch-new-apply')}.click()`);
  await until('!sketchCreateBusy && !documentMutationBusy && document.getElementById("status").textContent==="Created verified sketch."','Path sketch');
  assert.equal(await evaluate(`${$('sketch-select')}.value`),ids.sketch);
  await change('sketch-span','180');await change('sketch-grid','1');await evaluate(`${$('sketch-construction')}.checked=false`);
  const drawn=()=>logicalSource()['sketches.json'].sketches.find(s=>s.id===ids.sketch).entities;

  // Imprecise clicks round to the grid; the same place twice is no line.
  await change('sketch-tool','line');await pointer(.2,-.2);await pointer(.1,-.1);
  assert.match(await status(),/^Line refused/);assert.equal(await evaluate('sketchDraft'),null);
  await pointer(.2,-.2);await pointer(.2,29.8);
  assert.deepEqual((await evaluate('sketchDraft')).slice(0,2).map(p=>[p.x,p.y]),[['0.000 mm','0.000 mm'],['0.000 mm','30.000 mm']]);
  await apply();
  checks.push('imprecise canvas clicks round to the grid and a line without length refuses');

  await change('sketch-arc-direction','cw');await evaluate(`${$('sketch-arc-sector')}.checked=false`);
  await change('sketch-tool','arc');await pointer(20.2,29.8);await pointer(.9,30.8,'pointermove');
  assert.equal(await evaluate('!!document.getElementById("sketch-shared-point")'),true);
  await pointer(.9,30.8);await pointer(20.2,49.8,'pointermove');
  assert.equal(await evaluate('!!document.getElementById("sketch-shared-point")'),false);
  await pointer(20.2,49.8);
  assert.match(await status(),/Joined to ent:line_1_b\./);
  assert.deepEqual(await evaluate('sketchDraft'),[{operation:'arc',id:'ent:arc_1',center_x:'20.000 mm',center_y:'30.000 mm',start_point:'ent:line_1_b',end_direction_x:'20.000 mm',end_direction_y:'50.000 mm',clockwise:true,close_sector:false,construction:false}]);
  await apply();assert.equal(drawn().length,6);
  await change('sketch-tool','line');await pointer(20.5,50.4);await pointer(45.2,49.8);
  assert.match(await status(),/Joined to ent:arc_1_end\./);
  await apply();
  assert.equal(drawn().length,8);assert.equal(drawn().find(e=>e.id==='ent:line_2').start,'ent:arc_1_end');
  checks.push('a click near an existing end shows and shares that point for lines and arcs');

  await until('!sweepControls.busy() && document.querySelectorAll("#sweep-choice option").length>0','Sweep choices');
  await change('sweep-choice',JSON.stringify({sketch_feature:'feature:pipe',profile_ref:'sketch:pipe/profile:outer',path_sketch_feature:ids.feature}));
  await evaluate(`${$('sweep-form')}.requestSubmit()`);
  await until('!sweepControls.busy() && !document.getElementById("sweep-preview").hidden','Drawn sweep review');
  assert.match(await evaluate(`${$('sweep-effect')}.textContent`),/86\.4159\d* mm long[\s\S]*6787\.09\d+ mm³/);
  await evaluate(`${$('sweep-cancel')}.click()`);
  checks.push('a path drawn with clicks only is offered for a sweep with the exact volume');

  // An arc takes a radius or diameter like a circle (P17-047).
  const undrawn=source();await change('sketch-tool','select');await change('constraint-kind','horizontal');
  await evaluate(`document.querySelector('[data-source-id="ent:arc_1"]').dispatchEvent(new MouseEvent('click',{bubbles:true}))`);
  assert.deepEqual(await evaluate(`[${$('constraint-kind')}.value,${$('constraint-target-a')}.value,${$('constraint-value-label')}.hidden]`),['radius','ent:arc_1',false]);
  for(const [kind,value] of [['radius','20 mm'],['diameter','40 mm']]) {
    await change('constraint-kind',kind);assert.equal(await evaluate(`${$('constraint-target-a')}.value`),'ent:arc_1');
    await evaluate(`${$('constraint-value')}.value=${JSON.stringify(value)};${$('constraint-value')}.dispatchEvent(new Event("input",{bubbles:true}));${$('sketch-constraint-form')}.requestSubmit()`);
    await until('!sketchBusy && !document.getElementById("sketch-review").hidden','Arc size review');
    assert.deepEqual(await evaluate('reviewedSketch.edit.operations.map(o=>[o.operation,o.target,o.expr])'),[[kind,'ent:arc_1',value]]);assert.equal(source(),undrawn);
  }
  await evaluate(`${$('sketch-clear')}.click()`);await change('constraint-kind','horizontal');
  checks.push('an arc picked on the canvas takes a radius or a diameter');

  // The arc can give up its angles (P17-050); this only reviews it.
  assert.deepEqual(await evaluate('sketchRow().releasable_arcs'),['ent:arc_1']);
  await evaluate(`document.querySelector('[data-source-id="ent:arc_1"]').dispatchEvent(new MouseEvent('click',{bubbles:true}))`);
  assert.equal(await evaluate(`${$('release-target')}.value`),'ent:arc_1');
  await evaluate(`${$('sketch-release-form')}.requestSubmit()`);
  await until('!sketchBusy && !document.getElementById("sketch-review").hidden','Arc release review');
  assert.deepEqual(await evaluate('reviewedSketch.edit.operations'),[{operation:'release_arc',id:'ent:arc_1'}]);assert.equal(source(),undrawn);
  await evaluate(`${$('sketch-clear')}.click()`);assert.equal(await evaluate(`${$('release-target')}.value`),'');
  await change('constraint-kind','horizontal');
  checks.push('an arc picked on the canvas can be released to turn with its lines');

  // An existing point off the arc is refused by the backend, not bent into place.
  const before=source();
  await change('sketch-tool','arc');await pointer(30,20);await pointer(45,50);await pointer(0,0);
  await evaluate(`${$('sketch-form')}.requestSubmit()`);
  await until('!sketchBusy && document.getElementById("status").textContent.startsWith("Sketch refused:")','Off-arc refusal');
  assert.match(await status(),/mm away from the arc/);assert.equal(source(),before);
  // With the grid off, places away from points stay as clicked.
  await change('sketch-grid','0');await change('sketch-tool','line');await pointer(-30.4,-20.3);await pointer(-12.3,-7.4);
  assert(Math.abs(parseFloat(await evaluate('sketchDraft[0].x'))+30.4)<.5);assert(!(await evaluate('sketchDraft')).slice(0,2).every(p=>/\.000 mm$/.test(p.x)&&/\.000 mm$/.test(p.y)));
  await change('sketch-grid','1');assert.equal(await evaluate('sketchDraft'),null);assert.equal(source(),before);
  await change('sketch-tool','select');await change('sketch-span','120');await change('sketch-arc-direction','ccw');
  checks.push('an existing point off the arc refuses without changes and the grid can be turned off');

  // A line that leaves the arc at a corner turns level, the arc's direction there.
  const path=logicalSource();
  await change('sketch-span','180');await change('sketch-tool','line');await pointer(20.5,50.4);await pointer(44.8,56.2);await apply();
  const kinked=logicalSource(),level=()=>evaluate('(()=>{const at=id=>sketchRow().solved.entities.find(e=>e.id===id).y;return at("ent:line_3_b")-at("ent:arc_1_end");})()');
  assert(await level()>.004);
  const select=(id,shift)=>evaluate(`${$('sketch-tool')}.value="select";Array.from(document.querySelectorAll("#sketch-canvas [data-source-id]")).find(e=>e.dataset.sourceId===${JSON.stringify(id)}).dispatchEvent(new MouseEvent("click",{bubbles:true,shiftKey:${shift}}))`);
  await select('ent:line_3',false);await select('ent:arc_1',true);
  assert.deepEqual(await evaluate(`["constraint-kind","constraint-target-a","constraint-target-b"].map(id=>document.getElementById(id).value)`),['tangent','ent:line_3','ent:arc_1']);
  assert.equal(await evaluate(`${$('constraint-b-name')}.textContent`),'Circle or arc');
  assert.equal(await evaluate('document.querySelectorAll("#sketch-canvas .sketch-selected").length'),2);
  await evaluate(`${$('sketch-constraint-form')}.requestSubmit()`);
  await until('!sketchBusy && !document.getElementById("sketch-review").hidden','Tangent review');
  await evaluate(`${$('sketch-apply')}.click()`);
  await until('!sketchBusy && !documentMutationBusy && document.getElementById("status").textContent==="Applied verified sketch edit."','Tangent apply');
  assert(Math.abs(await level())<1e-8);
  assert.deepEqual(logicalSource()['sketches.json'].sketches.find(s=>s.id===ids.sketch).constraints.map(c=>[c.type,c.line,c.curve]),[['tangent','ent:line_3','ent:arc_1']]);
  for(const wanted of [kinked,path]) {
    await evaluate(`${$('undo-btn')}.click()`);
    await until('!documentMutationBusy && document.getElementById("status").textContent==="Undid document edit"','Tangent history');
    assert.deepEqual(logicalSource(),wanted);await evaluate(`${$('status')}.textContent=""`);
  }
  await change('constraint-kind','horizontal');
  checks.push('a line and an arc picked on the canvas become tangent; Undo restores the corner');

  // A third line turns down at a corner, which one arc then rounds.
  await change('sketch-span','180');await change('sketch-tool','line');await pointer(45.2,49.8);await pointer(45.2,19.8);await apply();
  const square=logicalSource(),end=drawn().find(e=>e.id==='ent:line_3_b');
  assert.equal(drawn().find(e=>e.id==='ent:line_3').start,'ent:line_2_b');
  assert.deepEqual(await evaluate('sketchRow().corner_targets.points'),['ent:line_2_b']);
  assert.equal(await evaluate(`${$('corner-review')}.disabled`),true);
  // Two lines picked on the canvas form a pair; the kind can change without picking again.
  const picked=()=>evaluate(`["constraint-kind","constraint-target-a","constraint-target-b"].map(id=>document.getElementById(id).value)`);
  await select('ent:line_2',false);await select('ent:line_3',true);
  assert.deepEqual(await picked(),['parallel','ent:line_2','ent:line_3']);
  assert.equal(await evaluate(`${$('constraint-b-name')}.textContent`),'Second line');
  await change('constraint-kind','equal_length');assert.deepEqual(await picked(),['equal_length','ent:line_2','ent:line_3']);
  await change('constraint-kind','perpendicular');assert.deepEqual(await picked(),['perpendicular','ent:line_2','ent:line_3']);
  await evaluate(`${$('sketch-constraint-form')}.requestSubmit()`);
  await until('!sketchBusy && !document.getElementById("sketch-review").hidden','Line pair review');assert.deepEqual(logicalSource(),square);
  await evaluate(`${$('sketch-apply')}.click()`);
  await until('!sketchBusy && !documentMutationBusy && document.getElementById("status").textContent==="Applied verified sketch edit."','Line pair apply');
  assert.deepEqual(logicalSource()['sketches.json'].sketches.find(s=>s.id===ids.sketch).constraints.map(c=>[c.type,c.line_a,c.line_b]),[['perpendicular','ent:line_2','ent:line_3']]);
  assert(Math.abs(await evaluate('(()=>{const at=id=>sketchRow().solved.entities.find(e=>e.id===id),run=id=>{const l=at(id),a=at(l.start),b=at(l.end),n=Math.hypot(b.x-a.x,b.y-a.y);return[(b.x-a.x)/n,(b.y-a.y)/n];},p=run("ent:line_2"),q=run("ent:line_3");return p[0]*q[0]+p[1]*q[1];})()'))<1e-8);
  await evaluate(`${$('undo-btn')}.click()`);
  await until('!documentMutationBusy && document.getElementById("status").textContent==="Undid document edit"','Line pair history');
  assert.deepEqual(logicalSource(),square);await evaluate(`${$('status')}.textContent=""`);
  await select('ent:line_2',false);await select('ent:line_3',true);await change('constraint-kind','angle');
  assert.deepEqual(await picked(),['angle','ent:line_2','ent:line_3']);assert.equal(await evaluate(`${$('constraint-angle-label')}.hidden`),false);
  await evaluate(`${$('constraint-angle')}.value="100 deg";${$('constraint-angle')}.dispatchEvent(new Event("input",{bubbles:true}))`);
  await evaluate(`${$('sketch-constraint-form')}.requestSubmit()`);
  await until('!sketchBusy && !document.getElementById("sketch-review").hidden','Angle review');await evaluate(`${$('sketch-apply')}.click()`);
  await until('!sketchBusy && !documentMutationBusy && document.getElementById("status").textContent==="Applied verified sketch edit."','Angle apply');
  const seen=await evaluate('(()=>{const at=id=>sketchRow().solved.entities.find(e=>e.id===id),l=at("ent:line_2"),m=at("ent:line_3"),p=at(l.start),v=at(l.end),q=at(m.end),a=[p.x-v.x,p.y-v.y],b=[q.x-v.x,q.y-v.y];return Math.atan2(Math.abs(a[0]*b[1]-a[1]*b[0]),a[0]*b[0]+a[1]*b[1])*180/Math.PI;})()');
  assert(Math.abs(seen-100)<1e-4,`${seen}`);
  await evaluate(`${$('undo-btn')}.click()`);
  await until('!documentMutationBusy && document.getElementById("status").textContent==="Undid document edit"','Angle history');
  assert.deepEqual(logicalSource(),square);await evaluate(`${$('status')}.textContent=""`);await change('constraint-kind','horizontal');
  checks.push('two lines picked on the canvas become parallel, square, equal in length or angled; Undo restores them');
  // The free end goes to the middle of the first line, or mirrors its start across the second line.
  const first=drawn().find(e=>e.id==='ent:line_1'),targetsNow=()=>evaluate(`["constraint-kind","constraint-target-a","constraint-target-b","constraint-target-c"].map(id=>document.getElementById(id).value)`);
  const offsets=`(()=>{const at=id=>sketchRow().solved.entities.find(e=>e.id===id),p=at("ent:line_3_b"),s=at(${JSON.stringify(first.start)}),e=at(${JSON.stringify(first.end)}),l=at("ent:line_2"),u=at(l.start),v=at(l.end),d=[v.x-u.x,v.y-u.y];return {on:Math.abs((p.x-s.x)*(e.y-s.y)-(p.y-s.y)*(e.x-s.x))/Math.hypot(e.x-s.x,e.y-s.y),middle:Math.hypot(p.x-(s.x+e.x)/2,p.y-(s.y+e.y)/2),mirror:Math.max(Math.abs((p.x-s.x)*d[0]+(p.y-s.y)*d[1]),Math.abs(((p.x+s.x)/2-u.x)*d[1]-((p.y+s.y)/2-u.y)*d[0]))/Math.hypot(...d)};})()`;
  for(const [picks,wanted,key,start="horizontal"] of [[['ent:line_3_b','ent:line_1'],['point_on_line','ent:line_3_b','ent:line_1',''],'on','point_on_line'],[['ent:line_3_b','ent:line_1'],['midpoint','ent:line_3_b','ent:line_1',''],'middle'],[['ent:line_3_b',first.start,'ent:line_2'],['symmetric','ent:line_3_b',first.start,'ent:line_2'],'mirror']]) {
    await change('constraint-kind',start);
    for(const [n,id] of picks.entries())await select(id,n>0);
    assert.deepEqual(await targetsNow(),wanted);assert.equal(await evaluate(`${$('constraint-c-label')}.hidden`),key!=='mirror');
    assert((await evaluate(offsets))[key]>.001);
    await evaluate(`${$('sketch-constraint-form')}.requestSubmit()`);
    await until('!sketchBusy && !document.getElementById("sketch-review").hidden',`${key} review`);await evaluate(`${$('sketch-apply')}.click()`);
    await until('!sketchBusy && !documentMutationBusy && document.getElementById("status").textContent==="Applied verified sketch edit."',`${key} apply`);
    assert((await evaluate(offsets))[key]<1e-8);
    await evaluate(`${$('undo-btn')}.click()`);
    await until('!documentMutationBusy && document.getElementById("status").textContent==="Undid document edit"',`${key} history`);
    assert.deepEqual(logicalSource(),square);await evaluate(`${$('status')}.textContent=""`);
  }
  await change('constraint-kind','horizontal');
  checks.push('points and a line picked on the canvas give a point on the line, a middle point or a mirrored pair; Undo restores them');
  await select('ent:line_2_b',false);assert.equal(await evaluate(`${$('corner-target')}.value`),'ent:line_2_b');
  const input=async value=>evaluate(`${$('corner-radius')}.value=${JSON.stringify(value)};${$('corner-radius')}.dispatchEvent(new Event("input",{bubbles:true}))`);
  await input('40 mm');await evaluate(`${$('sketch-corner-form')}.requestSubmit()`);
  await until('!sketchBusy && document.getElementById("status").textContent.startsWith("Sketch refused:")','Oversized corner refusal');
  assert.match(await status(),/the radius does not fit/);assert.deepEqual(logicalSource(),square);
  await select('ent:line_2_b',false);await input('8 mm');await evaluate(`${$('sketch-corner-form')}.requestSubmit()`);
  await until('!sketchBusy && !document.getElementById("sketch-review").hidden','Corner review');assert.deepEqual(logicalSource(),square);
  await evaluate(`${$('sketch-apply')}.click()`);
  await until('!sketchBusy && !documentMutationBusy && document.getElementById("status").textContent==="Applied verified sketch edit."','Corner apply');
  assert(drawn().some(e=>e.id==='ent:round_1'&&e.type==='arc'));assert(!drawn().some(e=>e.id==='ent:line_2_b'));
  await until('!sweepControls.busy() && document.querySelectorAll("#sweep-choice option").length>0','Rounded sweep choices');
  await change('sweep-choice',JSON.stringify({sketch_feature:'feature:pipe',profile_ref:'sketch:pipe/profile:outer',path_sketch_feature:ids.feature}));
  await evaluate(`${$('sweep-form')}.requestSubmit()`);
  await until('!sweepControls.busy() && !document.getElementById("sweep-preview").hidden','Rounded sweep review');
  const drop=50-parseFloat(end.y),long=30+10*Math.PI+25+drop-16+4*Math.PI;assert.equal(end.x,'45.000 mm');
  const shown=Number((await evaluate(`${$('sweep-effect')}.textContent`)).match(/([\d.]+) mm long/)[1]);assert(Math.abs(shown-long)<1e-3,`${shown} ${long}`);
  await evaluate(`${$('sweep-cancel')}.click()`);
  for(const wanted of [square,path]) {
    await evaluate(`${$('undo-btn')}.click()`);
    await until('!documentMutationBusy && document.getElementById("status").textContent==="Undid document edit"','Corner history');
    assert.deepEqual(logicalSource(),wanted);await evaluate(`${$('status')}.textContent=""`);
  }
  await change('sketch-span','120');
  checks.push('a corner picked on the canvas becomes an arc and its path a pipe; a radius without room refuses');
  return checks;
}
