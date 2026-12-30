// SPDX-License-Identifier: MIT
// Synthetic private draft metadata. No file picker, daemon or NAS is involved.
language = testViewport[0] > 600 ? 'zh-CN' : 'en';
chosen = {folders:[
  {space:'1',path:'/',name:'Personal',mode:'lazy'},
  {space:'3',path:'/',name:'Archive',mode:'mount'},
]};
const records = [
  {id:'a'.repeat(64),path:'/资料/notes.md',space:'1',created:1798643200,size:2048,
    phase:'unconfirmed',comparable:true},
  {id:'b'.repeat(64),path:'/projects/'+'editor-'.repeat(12)+'report.txt',space:'1',created:1798643000,
    size:640,phase:'conflict',comparable:true},
];
const original = window.__TAURI_INTERNALS__.invoke;
let cancelSave = true;
const calls = [];
window.__TAURI_INTERNALS__.invoke = async (cmd,args) => {
  const {action,kw} = args;
  calls.push(action);
  if (action === 'state') {
    const s = await original(cmd,args);
    Object.assign(s,{importDrive:false, mounted:true,pendingEdits:records.length,readOnly:false,
      recoveryFolder:records.length ? '/home/example/.local/share/pinedock-v2/pending' : undefined});
    s.locations[0].pendingEdits = records.length;
    s.locations[0].mounted = !records.length;
    s.locations[1].mounted = true;
    return s;
  }
  if (action === 'recovery_list') return records.map(r=>({...r}));
  if (action.startsWith('recovery_')) {
    expect(!kw.dest && !kw.local,'renderer supplied a local destination');
    const i = records.findIndex(d=>d.id===kw.id);
    expect(i!==-1,'invalid draft');
    if(action === 'recovery_compare') return {result:kw.id.startsWith('a')?'same':'different'};
    if(action === 'recovery_export') return {};
    if(action === 'recovery_keep' && cancelSave){cancelSave=false;return {cancelled:true};}
    expect(action===(kw.id.startsWith('a')?'recovery_resolve':'recovery_keep'),'wrong resolution');
    records.splice(i,1);
    return {resumed:true};
  }
  return original(cmd,args);
};
async function verifyDrafts(){
  for(let i=0;i<60&&!$('.file-setting');i++)await frame();
  $('.file-setting').click();
  for(let i=0;i<60&&!$('.drafts article');i++)await frame();
  await frame();
  const panel = $('.mapping-dialog');
  expect(panel && panel.scrollWidth<=panel.clientWidth+1,'mapping overflow');
  expect($('.drafts').textContent.includes('/资料/notes.md'),'missing remote path');
  expect($('.drafts').textContent.includes('2 KiB'),'size');
  expect($('.mounted-location .toggle-folder').disabled,'pending mount must be disabled');
  expect(!calls.includes('recovery_compare'),'compared before request');
  $('.compare-draft').click(); await frame();
  expect($('.resolve-draft')&&$('.draft-outcome.same'),'no match');
  $('.resolve-draft').click(); await frame();
  expect(records.length===1 && !$('.resolve-draft'),'unexpected draft archived');
  $('.compare-draft').click(); await frame();
  expect($('.keep-draft')&&!$('.resolve-draft'),'different contents may not be dismissed');
  $('.export-draft').click(); await frame();
  expect($('.draft-outcome span') && records.length===1,'export must leave draft pending');
  $('.keep-draft').click(); await frame();
  expect(records.length===1 && $('.keep-draft'),'save cancellation discarded draft');
  $('.keep-draft').click(); await frame();
  expect(!$('.drafts')&&!records.length&&!$('.recovery-link'),'drafts not cleared');
  expect(!calls.some(a=>/upload|sync_apply|item_change/.test(a)),'unexpected publication');
  document.title = 'OK per-file recovery, no uploads, cancel and archive '+innerWidth;
}
verifyDrafts().catch(e=>{document.title='ERROR '+e.message;});
