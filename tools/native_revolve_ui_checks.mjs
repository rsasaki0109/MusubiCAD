// ADR-116 actual product forms and unchanged real IPC on Linux and Windows.
import assert from 'node:assert/strict';
import {cpSync, realpathSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

export async function checkNativeRevolves({evaluate,until,source,logicalSource,partPath}) {
  const checks=[], fixture=fileURLToPath(new URL('../examples/native_revolve_profile.ocad.d',import.meta.url));
  assert.notEqual(realpathSync(partPath),realpathSync(fixture));
  await until('!documentMutationBusy && !featureBusy && !sketchBusy && !sketchCreateBusy && !holeControls.busy() && !revolveControls.busy()','Prior fixture idle');
  cpSync(fixture,partPath,{recursive:true});
  await evaluate('globalThis.__revolveLoaded=false;loadDocument(currentPath).then(()=>{globalThis.__revolveLoaded=true;})');
  await until('globalThis.__revolveLoaded && featureTree?.rows.some(r=>r.id==="feature:revolve_axis") && !document.getElementById("revolve-review").disabled && document.getElementById("status").textContent.startsWith("Loaded ")','Revolve profile loaded');
  const $=id=>`document.getElementById(${JSON.stringify(id)})`;
  const text=id=>evaluate(`${$(id)}.textContent`);
  async function change(id,value,event='change') { await evaluate(`${$(id)}.value=${JSON.stringify(value)};${$(id)}.dispatchEvent(new Event(${JSON.stringify(event)},{bubbles:true}))`); }
  async function stable() { return {source:source(),history:await evaluate('JSON.stringify(documentHistoryState)')}; }
  const initial=logicalSource();
  const datum='feature:revolve_axis', down='-Y';
  const feature=()=>logicalSource()['features.json'].feature_nodes.find(n=>n.id==='feature:revolve_1');
  async function choose(axis,angle) {
    await change('revolve-axis',axis);assert.equal(await evaluate(`${$('revolve-axis')}.value`),axis);
    await change('revolve-angle',angle,'input');await change('revolve-name','Reviewed bushing','input');
  }
  async function review() {
    const before=source();await evaluate(`${$('revolve-form')}.requestSubmit()`);
    await until('!revolveControls.busy() && !document.getElementById("revolve-preview").hidden','Revolve review');assert.equal(source(),before);
  }
  async function history(operation) {await evaluate(`${$(operation+'-btn')}.click()`);await until(`!documentMutationBusy && document.getElementById("status").textContent===${JSON.stringify(operation==='undo'?'Undid document edit':'Redid document edit')}`,'Revolve history');}
  async function createAndReplay() {
    await evaluate(`${$('revolve-apply')}.click()`);await until('!revolveControls.busy() && !documentMutationBusy && document.getElementById("status").textContent==="Created verified revolve."','Revolve apply');
    const now=logicalSource();assert.deepEqual(now['sketches.json'],initial['sketches.json']);
    assert.deepEqual(now['features.json'].feature_nodes.filter(n=>n.id!=='feature:revolve_1'),initial['features.json'].feature_nodes);
    assert.equal(await evaluate(`${$('revolve-review')}.disabled`),true);
    const created=feature().definition;
    await history('undo');assert.deepEqual(logicalSource(),initial);await history('redo');assert.deepEqual(logicalSource(),now);await history('undo');
    return created;
  }

  assert.equal(await evaluate(`${$('revolve-profile')}.options.length`),1);
  assert.deepEqual(await evaluate(`Array.from(${$('revolve-axis')}.options).map(o=>o.textContent)`),['Global +Y','Global -Y','Movable in-plane axis']);
  await choose(datum,'turn_angle');await review();
  // Radii 10/20 mm, height 20 mm, quarter turn: 1500*pi mm3.
  assert.match(await text('revolve-effect'),/90\.000000 deg about Movable in-plane axis.*Inner radius 10\.000000 mm, outer radius 20\.000000 mm, height 20\.000000 mm/);
  assert.match(await text('revolve-effect'),/4712\.388980 mm³/);
  await evaluate(`${$('revolve-cancel')}.click()`);assert(await evaluate(`${$('revolve-preview')}.hidden`));assert.deepEqual(logicalSource(),initial);
  checks.push('native rectangle and global/datum axis dropdowns show backend radii; the quarter-turn review matches 1500*pi mm3 and stays read-only');

  await choose(datum,'turn_angle');await review();
  let created=await createAndReplay();
  assert.equal(created.type,'revolve');assert.equal(created.axis_feature,'feature:revolve_axis');assert.equal(created.angle_expr,'turn_angle');assert.equal(created.operation,'new_body');
  checks.push('native Create appends one revolve with live datum-axis and angle sources and supports canonical Undo/Redo');

  // The made revolve goes from a quarter turn to 120 deg: 2000*pi mm3.
  await history('redo');const quarter=logicalSource();
  const angle=`document.querySelector('[data-feature-id="feature:revolve_1"] [data-field="revolve_angle"]')`;
  const setAngle=value=>evaluate(`(()=>{const e=${angle};e.value=${JSON.stringify(value)};e.dispatchEvent(new Event("input",{bubbles:true}));e.closest('label').nextElementSibling.click();})()`);
  assert.equal(await evaluate(`${angle}.value`),'turn_angle');assert.match(await evaluate(`${angle}.closest('label').textContent`),/deg, rad, or angle parameter names/);
  await setAngle('120 deg');await until('!featureBusy && !document.getElementById("feature-review").hidden','Angle review');assert.deepEqual(logicalSource(),quarter);
  assert.match(await text('feature-effect'),/revolve_angle = 120 deg\. Result: 6283\.185 mm³/);
  await evaluate('setStatus("applying");document.getElementById("feature-apply").click()');
  await until('!featureBusy && !documentMutationBusy && document.getElementById("status").textContent==="Applied verified feature edit."','Angle apply');
  assert.equal(feature().definition.angle_expr,'120 deg');
  for(const wrong of ['120 mm','361 deg']){const before=logicalSource();await evaluate('setStatus("ready")');await setAngle(wrong);await until('!featureBusy && document.getElementById("status").textContent.startsWith("Edit refused:")','Angle refusal');assert.deepEqual(logicalSource(),before);}
  await history('undo');assert.deepEqual(logicalSource(),quarter);await history('undo');assert.deepEqual(logicalSource(),initial);
  checks.push('a made revolve changes its angle in the feature tree, refuses wrong units and more than a turn, and Undo restores it');

  await choose(down,'360 deg');await review();
  // Radii 15/25 mm, height 20 mm, full turn: 8000*pi mm3.
  assert.match(await text('revolve-effect'),/full turn about Global -Y/);assert.match(await text('revolve-effect'),/25132\.741229 mm³/);
  created=await createAndReplay();assert.equal(created.axis_feature,undefined);assert.deepEqual(created.axis_direction_m.map(Number),[0,-1,0]);assert.equal(created.angle_expr,'360 deg');
  checks.push('native reversed global axis and explicit full turn match 8000*pi mm3');

  for(const angle of ['90','90 mm','axis_u','0 deg','-90 deg','361 deg']) {
    await choose(datum,angle);const before=await stable();
    await evaluate(`${$('revolve-form')}.requestSubmit()`);await until('!revolveControls.busy() && document.getElementById("status").textContent.startsWith("Revolve refused:")','Native revolve refusal');
    assert.deepEqual(await stable(),before);assert(await evaluate(`${$('revolve-preview')}.hidden`));
    await evaluate('setStatus("ready")');
  }
  checks.push('native unitless, wrong-kind, zero, negative and over-full angles refuse without source or history changes');

  for(const [id,value,event] of [['revolve-name','Changed name','input'],['revolve-angle','45 deg','input'],['revolve-axis',down,'change'],['sketch-span','300','change']]) {
    await choose(datum,'turn_angle');await review();await change(id,value,event);assert(await evaluate(`${$('revolve-preview')}.hidden`),id);
  }
  await choose(datum,'turn_angle');
  await evaluate(`${$('revolve-form')}.requestSubmit();document.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape",bubbles:true}))`);
  await until('!revolveControls.busy()','Late revolve review after Escape');assert(await evaluate(`${$('revolve-preview')}.hidden`));assert.deepEqual(logicalSource(),initial);
  checks.push('native field, axis and view changes and Escape invalidate a review, including one still in flight');

  await evaluate('document.getElementById("param-param:axis_u").focus();document.getElementById("param-param:axis_u").value="10 mm";document.getElementById("param-param:axis_u").blur()');
  await until('!documentMutationBusy && document.getElementById("status").textContent==="Updated axis_u"','Datum axis moves');
  await choose(datum,'180 deg');assert.match(await text('revolve-info'),/Inner radius 5\.000000 mm, outer radius 15\.000000 mm/);
  await review();assert.match(await text('revolve-effect'),/6283\.185307 mm³/);
  await evaluate(`${$('revolve-cancel')}.click()`);
  checks.push('moving the datum axis refreshes the offered radii and the reviewed 2000*pi mm3 volume');
  return checks;
}
