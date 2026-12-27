// ADR-152 actual product form: a part beside its versions in Git, on Linux and Windows.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {cpSync, mkdtempSync, readFileSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

export async function checkVersionCompare({evaluate,until,partPath}) {
  const checks=[], folder=mkdtempSync(join(tmpdir(),'musubicad versions ')), part=join(folder,'stock.ocad.d');
  const git=(...args)=>execFileSync('git',['-c','user.name=Test','-c','user.email=test@example.com','-c','commit.gpgsign=false',...args],{cwd:folder});
  const $=id=>`document.getElementById(${JSON.stringify(id)})`;
  const text=id=>evaluate(`${$(id)}.textContent`);
  const source=()=>readFileSync(join(part,'graph','parameters.json'),'utf8');
  async function load(path) {
    await until('!documentMutationBusy','idle before versions');
    await evaluate(`globalThis.__versionLoaded=false;loadDocument(${JSON.stringify(path)}).then(()=>{globalThis.__versionLoaded=true;})`);
    await until('globalThis.__versionLoaded','version fixture');
  }
  async function compare() {
    await evaluate(`${$('version-form')}.requestSubmit()`);
    await until(`!${$('version-result')}.hidden`,'version comparison');
  }
  try {
    // 40 x 30 mm stock: 10 mm high when committed, 7 mm on disk.
    cpSync(fileURLToPath(new URL('../examples/native_hole_stock.ocad.d',import.meta.url)),part,{recursive:true});
    await load(part);
    assert.match(await text('version-info'),/not in a Git repository/);
    assert(await evaluate(`${$('version-compare-btn')}.disabled`));
    checks.push('a part outside Git says so and offers no comparison');

    git('init','-q');git('add','-A');git('commit','-qm','Saved <b>stock</b>');
    await load(part);
    assert.equal(await evaluate(`${$('version-select')}.options.length`),1);
    assert.match(await text('version-select'),/Saved <b>stock<\/b>/);
    await compare();
    assert.match(await text('version-changes'),/The shape is the same\./);
    assert(await evaluate(`${$('version-only')}.disabled`));

    await evaluate('invoke("set_document_parameter_cmd",{path:currentPath,id:"param:stock_height",expr:"7 mm",history:null}).then(()=>loadDocument(currentPath)).then(()=>{globalThis.__versionLoaded=2;})');
    await until('globalThis.__versionLoaded===2','edited part');
    assert(await evaluate(`${$('version-result')}.hidden`));
    const before=source();
    await compare();
    assert.equal(await text('version-added'),'Added 0.000 mm³');
    assert.equal(await text('version-removed'),'Removed 3600.000 mm³');
    assert.equal(await text('version-unchanged'),'Unchanged 8400.000 mm³');
    assert.match(await text('version-changes'),/stock_height: 10 mm → 7 mm/);
    assert.equal(source(),before);
    checks.push('the saved 10 mm part beside the 7 mm part removes 3600 mm3, names the parameter and writes nothing');

    const picture=()=>evaluate(`${$('version-picture')}.src`);
    const seen=[await picture()];
    assert.match(seen[0],/^data:image\/png;base64,/);
    await evaluate(`${$('version-only')}.click()`);seen.push(await picture());
    await evaluate(`document.querySelector('#version-views [data-view="front"]').click()`);seen.push(await picture());
    await evaluate(`${$('version-only')}.click()`);seen.push(await picture());
    assert.equal(new Set(seen).size,4);
    await evaluate(`${$('version-close')}.click()`);
    assert(await evaluate(`${$('version-result')}.hidden`));
    checks.push('views and the changes alone switch without another request');
  } finally {
    await load(partPath);
    rmSync(folder,{recursive:true,force:true});
  }
  return checks;
}
