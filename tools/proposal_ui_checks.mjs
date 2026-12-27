// ADR-154 actual product form: review of a proposed change, on Linux and Windows.
import assert from 'node:assert/strict';
import {cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

export async function checkProposals({evaluate,until,partPath}) {
  const checks=[], folder=mkdtempSync(join(tmpdir(),'musubicad proposal ')), part=join(folder,'stock.ocad.d');
  const $=id=>`document.getElementById(${JSON.stringify(id)})`;
  const text=id=>evaluate(`${$(id)}.textContent`);
  const source=()=>['parameters','features','sketches'].map(name=>readFileSync(join(part,'graph',`${name}.json`),'utf8')).join('');
  const idle=()=>until('!documentMutationBusy && !proposalControls.busy()','idle proposals');
  async function load(path) {
    await idle();
    await evaluate(`globalThis.__proposalLoaded=false;loadDocument(${JSON.stringify(path)}).then(()=>{globalThis.__proposalLoaded=true;})`);
    await until('globalThis.__proposalLoaded','proposal fixture');
  }
  const height=expr=>({type:'set_parameter',id:'param:stock_height',expr});
  async function paste(proposal) {
    await idle();
    const value=typeof proposal==='string'?proposal:JSON.stringify(proposal);
    await evaluate(`(()=>{${$('proposal-text')}.value=${JSON.stringify(value)};${$('proposal-text')}.dispatchEvent(new Event('input',{bubbles:true}));${$('proposal-form')}.requestSubmit();})()`);
  }
  async function shown() { await until(`!${$('proposal-result')}.hidden`,'proposal result'); await idle(); }
  const light=max_kg=>({id:'assertion:light',name:'Light',severity:'required',type:'mass_range',min_kg:0,max_kg});
  try {
    // 40 x 30 x 10 mm stock: 0.0324 kg.
    cpSync(fileURLToPath(new URL('../examples/native_hole_stock.ocad.d',import.meta.url)),part,{recursive:true});
    await load(part);
    const before=source();
    await paste('not a proposal');
    await until(`/Proposal refused:.*not a DesignPatch/.test(${$('status')}.textContent)`,'malformed proposal');
    assert(await evaluate(`${$('proposal-result')}.hidden`));
    checks.push('text that is not a proposal is refused with the reason');

    // The first proposal also sets a condition for the next ones.
    await paste({intent:'<b>Lower</b>',rationale:'Saves material',operations:[height('9 mm'),{type:'add_assertion',assertion:light(0.03)}],
      expected_effects:[{type:'mass_delta_kg',min:-0.0033,max:-0.0032}]});
    await shown();
    assert.equal(await text('proposal-intent'),'<b>Lower</b>');
    assert.equal(await text('proposal-verdict'),'This proposal can be applied.');
    assert.equal(await text('proposal-removed'),'Removed 1200.000 mm³');
    assert.match(await text('proposal-changes'),/stock_height: 10 mm → 9 mm/);
    assert.match(await text('proposal-checks'),/MetLight: mass at most 0\.03 kg · would be 0\.02916 kg.*KeptPromise: Mass delta/);
    assert.match(await evaluate(`${$('proposal-picture')}.src`),/^data:image\/png;base64,/);
    assert.equal(source(),before);
    checks.push('a proposal shows its purpose, picture, volumes, changes, conditions and promises and writes nothing');

    await evaluate(`${$('proposal-apply')}.click()`);
    await until(`/^Applied the proposal/.test(${$('status')}.textContent)`,'applied proposal');
    await idle();
    assert.match(source(),/"9 mm"/);
    assert(await evaluate(`${$('proposal-result')}.hidden`));
    checks.push('Apply writes the reviewed proposal');

    const applied=source();
    await paste({operations:[height('12 mm')]});
    await shown();
    assert.match(await text('proposal-verdict'),/cannot be applied\. Light: mass at most 0\.03 kg, but it is 0\.03888 kg/);
    assert(await evaluate(`${$('proposal-apply')}.disabled`));
    assert.equal(await text('proposal-added'),'Added 3600.000 mm³');
    await paste({operations:[{type:'remove_assertion',id:'assertion:light'},height('12 mm')]});
    await until(`/It drops 1 condition/.test(${$('proposal-verdict')}.textContent)`,'dropped condition');await idle();
    assert.match(await text('proposal-checks'),/DropsLight: mass at most 0\.03 kg · would be 0\.03888 kg · would not be met/);
    await evaluate(`${$('proposal-discard')}.click()`);
    assert(await evaluate(`${$('proposal-result')}.hidden`));
    assert.equal(source(),applied);
    checks.push('a proposal that breaks a condition is shown but cannot be applied, and one that drops it says so');

    const file=join(folder,'proposal.json');
    writeFileSync(file,JSON.stringify({operations:[height('8 mm')]}));
    await evaluate(`invoke("review_proposal_cmd",{path:currentPath,request:{document_id:"doc:native_hole_stock",revision:featureTree.revision,source:{type:"file",path:${JSON.stringify(file)}}}}).then(result=>{globalThis.__proposalFile=result.changes[0];})`);
    await until('globalThis.__proposalFile==="stock_height: 9 mm → 8 mm"','proposal from a file');
    checks.push('a proposal is read from a file');
    await load(partPath);
  } finally { rmSync(folder,{recursive:true,force:true}); }
  return checks;
}
