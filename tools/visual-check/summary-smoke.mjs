// Run only against a desktop started with a disposable KW_AUTOMATION_PROFILE.
// This test creates synthetic notes and changes summary settings in that profile.
// Start the isolated desktop with node tools/visual-check/start-app.mjs 9337, then run:
// node tools/visual-check/summary-smoke.mjs --isolated-profile
// Assumes the default 1000x720 window: at 1280px and wider the Transcript tab is hidden by design, and a summary source link (`showSource`, components/NoteWorkspace.tsx) shows the row in the transcript side column instead, so the final Transcript-tab assertion fails there. The selected row is looked for in the note's transcript wherever it is drawn (KNEG-448).
if (!process.argv.includes('--isolated-profile')) throw Error('Use --isolated-profile only after starting the disposable test instance.');
import {startSummaryMock} from './summary-mock.mjs';
import assert from 'node:assert/strict';
import {writeFile} from 'node:fs/promises';
import {connectCdp} from './cdp.mjs';
import {requireVisualSession} from './app-windows.mjs';
const targets=await(await fetch('http://127.0.0.1:9337/json/list')).json();
const cdp=await connectCdp(targets.find(t=>t.url==='http://127.0.0.1:5183/').webSocketDebuggerUrl);
try {
 const diagnostics = await cdp.evaluate('window.__TAURI_INTERNALS__.invoke("diagnostics")');
 await requireVisualSession(diagnostics.logFile, 9337);
} catch (error) {
 await cdp.close();
 throw error;
}
const title = `Summary verification ${Date.now()} ? synthetic meeting`;
const mock=await startSummaryMock();
const invoke=(command,args={})=>cdp.evaluate(`window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)},${JSON.stringify(args)})`);
const config={enabled:true,provider:'self-hosted',model:'fixture',selfHostedUrl:mock.base,enterprise:false,language:'match',contextBudget:8192};
const wait=async(id,wanted)=>{const end=Date.now()+30000;while(Date.now()<end){const s=await invoke('note_summary_get',{id});if(wanted.includes(s.status))return s;await new Promise(r=>setTimeout(r,200));}throw Error('Summary timeout');};
try{
 await invoke('summary_settings_set',{settings:config});
 const segments=Array.from({length:36},(_,i)=>({text:('Vi diskuterar projektets leverans. ').repeat(9)+(i===0?'Vi beslutar att flytta lanseringen till oktober. Åsa skickar rapporten på fredag.':''),timestamp:i*60,endTimestamp:(i+1)*60}));
 const id=await invoke('notes_create',{request:{title,content:'Original notes stay here.',noteType:'meeting',transcript:JSON.stringify(segments)}});
 const generated=await wait(id,['succeeded','failed']);assert.equal(generated.status,'succeeded',generated.error);assert.ok(mock.requests>1);assert.equal(generated.completed,generated.total);assert.ok(generated.content.includes('#summary-source-s0'));
 const updated=await invoke('note_summary_update',{id,revision:generated.revision,content:generated.content+'\nUser-edited closing remark.\n'});assert.equal(updated.edited,true);
 await invoke('summary_settings_set',{settings:{...config,model:'bad'}});
 await invoke('note_summary_generate',{id,revision:updated.revision,replaceEdited:true,retry:false});
 const failed=await wait(id,['failed']);assert.equal(failed.content,updated.content);
 await invoke('summary_settings_set',{settings:{...config,model:'delayed'}});
 await invoke('note_summary_generate',{id,revision:failed.revision,replaceEdited:true,retry:false});
 await wait(id,['processing']);await invoke('note_summary_cancel',{id});
 assert.equal((await invoke('note_summary_get',{id})).status,'cancelled');
 await invoke('summary_settings_set',{settings:{...config,enabled:false}});
 await cdp.evaluate(`Array.from(document.querySelectorAll('button')).find(b=>b.textContent.trim().toLowerCase()==='dictation').click()`);
 await new Promise(r=>setTimeout(r,300));
 await cdp.evaluate(`Array.from(document.querySelectorAll('button')).find(b=>b.textContent.trim().toLowerCase()==='notes').click()`);
 await new Promise(r=>setTimeout(r,1200));
 await cdp.evaluate(`Array.from(document.querySelectorAll('.notes-entry')).find(b=>b.querySelector('.notes-entry-title')?.textContent===${JSON.stringify(title)}).click()`);
 await new Promise(r=>setTimeout(r,900));
 await cdp.evaluate(`Array.from(document.querySelectorAll('[role="tab"]')).find(b=>b.textContent==='Notes').click()`);
 await new Promise(r=>setTimeout(r,900));
 const text=await cdp.evaluate('document.body.innerText');assert.ok(text.toLowerCase().includes('ai summary'));assert.ok(text.includes('User-edited closing remark.'));
 // Plan 1 T2: an undo before the autosave saves nothing, and an undo after it is saved like any edit, as the exact stored text.
 const before=await invoke('note_summary_get',{id});
 const focusEnd=`(()=>{const el=document.querySelector('.summary-pane .ProseMirror');el.focus();const r=document.createRange();r.selectNodeContents(el.lastElementChild??el);r.collapse(false);const s=getSelection();s.removeAllRanges();s.addRange(r);})()`;
 const undo=async()=>{await cdp.evaluate(`document.querySelector('.summary-pane .ProseMirror').focus()`);for(const type of ['keyDown','keyUp'])await cdp.send('Input.dispatchKeyEvent',{type,key:'z',code:'KeyZ',windowsVirtualKeyCode:90,modifiers:2});};
 await cdp.evaluate(focusEnd);await new Promise(r=>setTimeout(r,100));
 await cdp.send('Input.insertText',{text:' Beta'});await new Promise(r=>setTimeout(r,300));await undo();await new Promise(r=>setTimeout(r,2000));
 const untouched=await invoke('note_summary_get',{id});assert.equal(untouched.revision,before.revision);assert.equal(untouched.content,before.content);
 await cdp.evaluate(focusEnd);await new Promise(r=>setTimeout(r,100));
 await cdp.send('Input.insertText',{text:' Beta'});await new Promise(r=>setTimeout(r,2000));
 const edited=await invoke('note_summary_get',{id});assert.equal(edited.revision,before.revision+1);assert.ok(edited.content.includes('Beta'));
 await undo();await new Promise(r=>setTimeout(r,2000));
 const undone=await invoke('note_summary_get',{id});assert.equal(undone.revision,before.revision+2);assert.equal(undone.content,before.content);
 const source = await cdp.evaluate(`document.querySelector('.summary-pane a[href^="#summary-source-"]')?.textContent`);
 assert.equal(source, '00:00:00');
 await cdp.evaluate(`document.querySelector('.summary-pane a[href^="#summary-source-"]').click()`);
 await new Promise(r=>setTimeout(r,200));
 assert.equal(await cdp.evaluate(`document.querySelector('[role="tab"][aria-selected="true"]').textContent`), 'Transcript');
 assert.ok(await cdp.evaluate(`document.querySelector('.note-detail .transcript .transcript-row-current') !== null`));
 await cdp.screenshot('target/summary-smoke/summary.png');
 await writeFile('target/summary-smoke/report.json',JSON.stringify({native:true,syntheticProvider:true,id,requests:mock.requests,tests:['automatic meeting enqueue','hierarchical long transcript','source references','editable separate summary','failed regeneration preserves edits','cancel','native Notes summary section','summary undo saved (plan 1 T2)'],text},null,2));
 console.log(JSON.stringify({id,requests:mock.requests,status:'passed'}));
}finally{await mock.close();await cdp.close();}
