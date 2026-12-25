// MCAD-P15-018: a new part from the product form to a first solid, with real IPC.
// The native save dialog cannot be driven here, so its result is passed to the
// same function the form calls. Every file is disposable, beside partPath.
import assert from 'node:assert/strict';
import {cpSync, existsSync, readFileSync, readdirSync, rmSync} from 'node:fs';
import {dirname, join} from 'node:path';
import {fileURLToPath} from 'node:url';

export async function checkNewPart({evaluate, until, partPath}) {
  const checks = [], chosen = join(dirname(partPath), 'new_part_check'), created = `${chosen}.ocad.d`;
  rmSync(created, {recursive: true, force: true});
  const $ = id => `document.getElementById(${JSON.stringify(id)})`;
  const status = text => `${$('status')}.textContent===${JSON.stringify(text)}`;
  const source = () => JSON.stringify(readdirSync(join(created, 'graph')).sort().map(f => [f, readFileSync(join(created, 'graph', f), 'utf8')]));
  const read = file => JSON.parse(readFileSync(join(created, file), 'utf8'));
  const set = (id, value, event = 'input') => evaluate(`${$(id)}.value=${JSON.stringify(value)};${$(id)}.dispatchEvent(new Event(${JSON.stringify(event)},{bubbles:true}))`);
  async function create(name) {
    await evaluate(`globalThis.__newPart=false;newPartControls.createAt(${JSON.stringify(chosen)},${JSON.stringify(name)}).then(()=>{globalThis.__newPart=true;})`);
    await until('globalThis.__newPart', 'New part finished');
  }
  await until('!documentMutationBusy && !featureBusy && !sketchBusy && !sketchCreateBusy && !libraryControls.busy()', 'Idle before new part');

  await evaluate(`${$('new-part-btn')}.click()`);
  assert.equal(await evaluate(`${$('new-part-form')}.hidden`), false);
  await create('Motor plate');
  assert.equal(await evaluate('currentPath'), created);
  assert(await evaluate(status('Created Motor plate. Add a sketch to begin.')));
  assert.equal(await evaluate(`${$('new-part-form')}.hidden`), true);
  assert.equal(await evaluate(`${$('undo-btn')}.disabled`), true);
  assert.equal(await evaluate('document.activeElement.id'), 'sketch-new-name');
  assert.equal(await evaluate(`${$('preview')}.hidden`), true);
  assert.match(await evaluate(`${$('preview-message')}.textContent`), /^No solid body yet/);
  assert.equal(await evaluate(`${$('preview-message')}.classList.contains('failed')`), false);
  const metadata = read('document.ocad.json');
  assert(JSON.stringify(metadata).includes('"doc:motor_plate"'));
  assert.deepEqual(read('graph/features.json').feature_nodes, []);
  checks.push('New part writes an empty part with a derived ID and opens it ready for a sketch');

  const before = source();
  await create('Other');
  assert.match(await evaluate(`${$('status')}.textContent`), /^Part not created: .*never overwrites/);
  await create(' ');
  assert.match(await evaluate(`${$('status')}.textContent`), /^Part not created: /);
  assert.equal(source(), before);
  assert.equal(await evaluate('currentPath'), created);
  checks.push('an existing document and an empty name are refused and the open part stays unchanged');

  await set('sketch-new-plane', 'XY', 'change');
  await evaluate(`${$('sketch-new-form')}.requestSubmit()`);
  await until(`!${$('sketch-new-preview')}.hidden`, 'Sketch review in new part');
  await evaluate(`${$('sketch-new-apply')}.click()`);
  await until(status('Created verified sketch.'), 'Sketch in new part');
  assert.equal(read('graph/sketches.json').sketches.length, 1);
  assert.equal(await evaluate(`${$('undo-btn')}.disabled`), false);
  await evaluate(`${$('undo-btn')}.click()`);
  await until(status('Undid document edit'), 'Undo first sketch');
  assert.deepEqual(read('graph/sketches.json').sketches, []);
  checks.push('the first sketch in the new part is created and Undo returns to the empty part');
  assert(existsSync(created));

  // Failures and drawings are told apart from an empty part by backend fields.
  assert.deepEqual(await evaluate(`[previewGap({failure:{error:"Fillet failed"}},"x"),previewGap(null,"no part")].map(g=>[g.failed,g.title,g.detail])`),
    [[true, 'This part could not be built', 'Fillet failed'], [true, 'Preview unavailable', 'no part']]);
  const solid = join(dirname(partPath), 'new_part_solid.ocad.d');
  rmSync(solid, {recursive: true, force: true});
  cpSync(fileURLToPath(new URL('../examples/cubic_plate.ocad.d', import.meta.url)), solid, {recursive: true});
  await evaluate(`globalThis.__newPart=false;loadDocument(${JSON.stringify(solid)}).then(()=>{globalThis.__newPart=true;})`);
  await until('globalThis.__newPart', 'Solid part loaded');
  assert.deepEqual(await evaluate(`[${$('preview')}.hidden,${$('preview-message')}.hidden,${$('pick-hint')}.hidden]`), [false, true, false]);
  assert(await evaluate(`${$('preview')}.src.startsWith("data:image/png")`));
  checks.push('a part without a body explains the next step and a solid part shows its image again');
  return checks;
}
