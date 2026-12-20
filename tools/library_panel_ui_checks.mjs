// ADR-114 Libraries panel through the actual product UI and unchanged real
// IPC (MCAD-P19-005). The assembly is a disposable copy of fastened_plate
// beside the disposable part, so the examples are never written.
import assert from 'node:assert/strict';
import {cpSync, readFileSync, rmSync} from 'node:fs';
import {dirname, join} from 'node:path';
import {fileURLToPath} from 'node:url';

export async function checkLibraryPanel({evaluate, until, partPath}) {
  const checks = [];
  const fixture = fileURLToPath(new URL('../examples/fastened_plate.ocad.d', import.meta.url));
  const assembly = join(dirname(partPath), 'library_panel_assembly.ocad.d');
  rmSync(assembly, {recursive: true, force: true});
  cpSync(fixture, assembly, {recursive: true});
  // Compare with LF endings: a Windows checkout copies CRLF JSON, while Undo
  // restores the canonical LF document.
  const source = () =>
    readFileSync(join(assembly, 'graph', 'assemblies.json'), 'utf8').replace(/\r\n/g, '\n');
  const $ = id => `document.getElementById(${JSON.stringify(id)})`;
  const statusIs = text => `document.getElementById("status").textContent===${JSON.stringify(text)}`;
  const idle = '!documentMutationBusy && !libraryControls.busy()';
  async function load(path) {
    await until(idle, 'Idle before load');
    await evaluate(`globalThis.__libraryLoaded=false;loadDocument(${JSON.stringify(path)}).then(()=>{globalThis.__libraryLoaded=true;})`);
    await until('globalThis.__libraryLoaded', 'Document loaded');
  }
  async function set(id, value, event = 'input') {
    await evaluate(`${$(id)}.value=${JSON.stringify(value)};${$(id)}.dispatchEvent(new Event(${JSON.stringify(event)},{bubbles:true}))`);
  }
  const text = async id => evaluate(`${$(id)}.textContent`);

  await load(assembly);
  await until(`!${$('library-panel')}.hidden`, 'Libraries panel shown for an assembly');
  assert.equal(await text('library-list'), 'fasteners: pin verified, 1 entry');
  assert.equal(await evaluate(`${$('library-entry')}.options.length`), 1);
  assert.equal(await evaluate(`${$('library-instance')}.options.length`), 4);
  await set('library-search', 'washer');
  assert.equal(await evaluate(`${$('library-entry')}.options.length`), 0);
  await set('library-search', 'screw');
  assert.equal(await evaluate(`${$('library-entry')}.options.length`), 1);
  checks.push('assembly shows the verified pin, a searchable catalogue and its four library instances');

  const initial = source();
  await set('library-insert-name', 'Screw 5');
  for (const [id, value] of [['library-x', '90'], ['library-y', '10'], ['library-z', '9'], ['library-rx', '180']]) await set(id, value);
  await evaluate(`${$('library-insert-form')}.requestSubmit()`);
  await until(`${idle} && !${$('library-insert-preview')}.hidden`, 'Insert review');
  assert.match(await text('library-insert-effect'), /instance:iso4762_screw of component:screw \(existing component\).*Volume 118\.39\d+ mm³.*BOM line grows from 2 to 3/);
  assert.equal(source(), initial);
  await set('library-x', '91');
  assert.equal(await evaluate(`${$('library-insert-preview')}.hidden`), true);
  checks.push('insert review reports the analytic screw volume and BOM line read-only; a form edit invalidates it');

  await set('library-x', '90');
  await evaluate(`${$('library-insert-form')}.requestSubmit()`);
  await until(`${idle} && !${$('library-insert-preview')}.hidden`, 'Insert review again');
  await evaluate(`${$('library-insert-apply')}.click()`);
  await until(`${idle} && ${statusIs('Inserted verified library part.')}`, 'Insert apply');
  assert.match(source(), /instance:iso4762_screw/);
  const inserted = source();
  await evaluate(`${$('undo-btn')}.click()`);
  await until(`!documentMutationBusy && ${statusIs('Undid document edit')}`, 'Undo insert');
  assert.equal(source(), initial);
  await evaluate(`${$('redo-btn')}.click()`);
  await until(`!documentMutationBusy && ${statusIs('Redid document edit')}`, 'Redo insert');
  assert.equal(source(), inserted);
  checks.push('Insert writes one verified instance and assembly Undo/Redo restore and re-apply it');

  await load(assembly);
  await set('library-insert-param-length', '40 mm');
  await evaluate(`${$('library-insert-form')}.requestSubmit()`);
  await until(`${idle} && document.getElementById("status").textContent.startsWith("Library insert refused:")`, 'Insert refusal');
  assert.equal(source(), inserted);
  checks.push('an out-of-range insert is refused without writing');

  await set('library-instance', 'instance:screw_1', 'change');
  await set('library-override-name', 'length', 'change');
  await set('library-override-value', '12 mm');
  await evaluate(`${$('library-override-form')}.requestSubmit()`);
  await until(`${idle} && !${$('library-override-preview')}.hidden`, 'Override review');
  assert.match(await text('library-override-effect'), /joins the length = 12 mm line \(2 to 3\)/);
  await evaluate(`${$('library-override-apply')}.click()`);
  await until(`${idle} && ${statusIs('Applied verified library override.')}`, 'Override apply');
  assert.match(await text('library-override-info'), /length = 12 mm/);
  await evaluate(`${$('library-override-form')}.requestSubmit()`);
  await until(`${idle} && !${$('library-override-preview')}.hidden`, 'No-op review');
  assert.match(await text('library-override-effect'), /Nothing changes/);
  assert.equal(await evaluate(`${$('library-override-apply')}.disabled`), true);
  checks.push('override review shows the BOM line move, Apply writes it and an unchanged value is a no-op');

  await load(partPath);
  assert.equal(await evaluate(`${$('library-panel')}.hidden`), true);
  rmSync(assembly, {recursive: true, force: true});
  checks.push('a part document hides the Libraries panel');
  return checks;
}
