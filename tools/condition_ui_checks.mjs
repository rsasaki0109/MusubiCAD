// ADR-153 actual product form: conditions a part must meet, on Linux and Windows.
import assert from 'node:assert/strict';
import {cpSync, existsSync, mkdtempSync, readFileSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

export async function checkConditions({evaluate,until,partPath}) {
  const checks=[], folder=mkdtempSync(join(tmpdir(),'musubicad conditions ')), part=join(folder,'stock.ocad.d');
  const $=id=>`document.getElementById(${JSON.stringify(id)})`;
  const text=id=>evaluate(`${$(id)}.textContent`);
  const file=name=>join(part,'graph',name);
  const heights=()=>readFileSync(file('parameters.json'),'utf8');
  const idle=()=>until('!documentMutationBusy && !conditionControls.busy()','idle conditions');
  async function load(path) {
    await idle();
    await evaluate(`globalThis.__conditionLoaded=false;loadDocument(${JSON.stringify(path)}).then(()=>{globalThis.__conditionLoaded=true;})`);
    await until('globalThis.__conditionLoaded','condition fixture');
  }
  const set=(id,value)=>evaluate(`(()=>{const field=${$(id)};field.value=${JSON.stringify(value)};field.dispatchEvent(new Event(field.tagName==='SELECT'?'change':'input',{bubbles:true}));})()`);
  async function fill(type,fields,{name,severity='required'}) {
    await set('condition-type',type);
    for (const [field,value] of Object.entries(fields)) await set(`condition-${type}-${field}`,value);
    await set('condition-severity',severity);await set('condition-name',name);
    await evaluate(`${$('condition-form')}.requestSubmit()`);
  }
  async function apply(count) {
    await until(`!${$('condition-preview')}.hidden`,'condition review');
    await evaluate(`${$('condition-apply')}.click()`);
    await until(`!documentMutationBusy && document.querySelectorAll('#condition-list li').length===${count}`,'condition applied');
    await idle();
  }
  const status=pattern=>until(`${pattern}.test(${$('status')}.textContent)`,'condition status');
  try {
    // 40 x 30 x 10 mm stock: 0.0324 kg.
    cpSync(fileURLToPath(new URL('../examples/native_hole_stock.ocad.d',import.meta.url)),part,{recursive:true});
    await load(part);
    assert.match(await text('condition-info'),/None yet/);

    await fill('mass_at_most',{max:'35'},{name:'Light'});
    await status('/Condition refused:.*needs a unit/');
    await fill('mass_at_most',{max:'30 g'},{name:'Light'});
    await status('/Condition refused:.*it is 0\\.0324 kg/');
    assert(!existsSync(file('assertions.json')));
    checks.push('a limit without a unit and one the part does not meet are refused with the reason');

    await fill('mass_at_most',{max:'35 g'},{name:'<b>Light</b>'});
    await until(`!${$('condition-preview')}.hidden`,'mass review');
    assert.match(await text('condition-effect'),/Add <b>Light<\/b>: mass at most 0\.035 kg · now 0\.0324 kg\. The part meets it\./);
    assert(!existsSync(file('assertions.json')));
    await apply(1);
    await fill('size_within',{x:'40 mm',y:'30 mm',z:'10 mm'},{name:'Fits',severity:'advisory'});
    await apply(2);
    assert.match(await text('condition-list'),/Met<b>Light<\/b>.*MetFits: size within 40 × 30 × 10 mm · now 40 × 30 × 10 mm · only reports/);
    assert.equal(await text('condition-info'),'All 2 met.');
    checks.push('reviewed conditions are written on Add only and shown as met with the measured value');

    const before=heights();
    // The Windows driver does not wait for promises, so the outcome is left in a global.
    const change=async height=>{
      await evaluate(`globalThis.__conditionChange=null;invoke("set_document_parameter_cmd",{path:currentPath,id:"param:stock_height",expr:"${height}",history:null}).then(()=>{globalThis.__conditionChange="";},error=>{globalThis.__conditionChange=String(error);});0`);
      await until('globalThis.__conditionChange!==null','height change');
      return evaluate('globalThis.__conditionChange');
    };
    assert.match(await change('12 mm'),/<b>Light<\/b>: mass at most 0\.035 kg, but it is 0\.03888 kg/);
    assert.equal(heights(),before);
    assert.equal(await change('10.5 mm'),'');
    await load(part);
    assert.equal(await text('condition-info'),'1 of 2 not met.');
    assert.equal(await evaluate(`document.querySelectorAll('#condition-list .reported').length`),1);
    checks.push('a change that breaks a required condition is refused unwritten; one that only reports is shown as not met');

    await evaluate(`document.querySelectorAll('#condition-list button')[1].click()`);
    await apply(1);
    await evaluate(`document.querySelector('#condition-list button').click()`);
    await apply(0);
    assert(!existsSync(file('assertions.json')));
    await load(part);
    assert.equal(await evaluate(`document.querySelectorAll('#condition-list li').length`),0);
    checks.push('removed conditions stay removed after reloading');

    await fill('length_range',{parameter:'stock_height',min:'5 mm',max:'11 mm'},{name:'Height'});
    await until(`!${$('condition-preview')}.hidden`,'range review');
    await evaluate(`document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}))`);
    assert(await evaluate(`${$('condition-preview')}.hidden`));
    assert(!existsSync(file('assertions.json')));
    checks.push('Escape drops a reviewed condition');
    await load(partPath);
  } finally { rmSync(folder,{recursive:true,force:true}); }
  return checks;
}
