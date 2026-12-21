#!/usr/bin/env node
/** Fixture-only enrollment and settings checks. Never opens the real application DB. */
import assert from "node:assert/strict";
import { resolve } from "node:path";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { clickText, openNotesEntry, openSettingsScreen, scriptConfirm, confirmQuestions } from "./snippets.mjs";
const url=process.argv[2] ?? "http://127.0.0.1:5197/?fixtures=1";
const out=resolve(process.argv[3] ?? ".validation/known-voices-remediation");
const browser=await launchEdge({port:9298,out,url,width:1440,height:900});
let cdp;
async function until(expression) {
  const deadline=Date.now()+10000;
  while(Date.now()<deadline) {if(await cdp.evaluate(expression))return;await new Promise(r=>setTimeout(r,50));}
  throw Error(`Timed out: ${expression}`);
}
try {
  cdp=await connectCdp(browser.target.webSocketDebuggerUrl);await cdp.send("Page.enable");
  await until("!!window.kw && !!document.querySelector('.app-titlebar')");
  await cdp.evaluate(openSettingsScreen("Meetings"));
  await until("!!document.querySelector('input[aria-label=\"Meeting language\"]')");
  assert.equal(await cdp.evaluate("[...document.querySelectorAll('h2')].some(x=>x.textContent.trim()==='Known voices')"),false);
  // Deliberately override IPC only inside this isolated fixture browser.
  await cdp.evaluate(`(()=>{window.voiceCalls=[];window.voiceReason='Keep the meeting recording to remember a voice.';window.voiceEnabled=true;window.voiceProfiles=[{id:1,displayName:'Ada',compatible:true}];const invoke=window.__TAURI_INTERNALS__.invoke;window.__TAURI_INTERNALS__.invoke=async(cmd,args,options)=>{if(cmd==='known_voices_status'){window.voiceCalls.push({cmd,args});return {enabled:window.voiceEnabled,ready:true,reason:null,enrollmentReason:args?.noteId ? window.voiceReason : null,voices:window.voiceProfiles};}if(cmd==='known_voices_set_enabled'){window.voiceEnabled=args.enabled;return;}if(cmd==='known_voice_delete'){window.voiceProfiles=[];return;}if(cmd==='known_voice_enroll'){window.voiceCalls.push({cmd,args});return 1;}return invoke(cmd,args,options);};})()`);
  await cdp.evaluate(clickText("button.nav-pill","Notes"));
  await until("!!document.querySelector('.notes-entry-title')");
  const title=await cdp.evaluate("[...document.querySelectorAll('.notes-entry-title')].map(x=>x.textContent).find(x=>x.startsWith('Weekly sync'))");
  await cdp.evaluate(openNotesEntry(title));await until("!!document.querySelector('button.transcript-speaker')");
  const open=async()=>{await cdp.evaluate("document.querySelector('button.transcript-speaker').click()");await until("!!document.querySelector('.transcript-rename input[type=checkbox]')");};
  await open();
  assert.equal(await cdp.evaluate("document.querySelector('.transcript-rename input[type=checkbox]').disabled"),true);
  assert.equal(await cdp.evaluate("document.querySelector('.transcript-rename').textContent.includes('Keep the meeting recording')"),true);
  await cdp.evaluate(clickText(".transcript-rename button","Cancel"));
  await cdp.evaluate("window.voiceReason='This note has no trustworthy voice turn metadata. Record a new meeting to remember this voice.'");
  await open();assert.equal(await cdp.evaluate("document.querySelector('.transcript-rename input[type=checkbox]').disabled"),true);
  await cdp.evaluate(clickText(".transcript-rename button","Cancel"));
  await cdp.evaluate("window.voiceReason=null");await open();
  assert.equal(await cdp.evaluate("document.querySelector('.transcript-rename input[type=checkbox]').disabled"),false);
  await cdp.evaluate("document.querySelector('.transcript-rename input[type=checkbox]').click()");
  await until("!!document.querySelector('.transcript-rename select')");
  assert.equal(await cdp.evaluate(`(() => {
    const form = document.querySelector('.transcript-rename');
    const toggle = form.querySelector('input[role=switch]');
    const picker = form.querySelector('select');
    return toggle.checked && toggle.offsetWidth === 52 && toggle.offsetHeight === 30
      && picker.offsetWidth === form.querySelector('input[type=text]').offsetWidth
      && form.scrollWidth <= form.clientWidth;
  })()`),true);
  await cdp.evaluate(`(() => {
    const picker = document.querySelector('.transcript-rename select');
    picker.value = '1';
    picker.dispatchEvent(new Event('change', { bubbles: true }));
  })()`);
  const toggleVoice = () => cdp.evaluate("document.querySelector('.transcript-rename input[role=switch]').click()");
  await toggleVoice();
  await until("!document.querySelector('.transcript-rename select')");
  await toggleVoice();
  await until("document.querySelector('.transcript-rename select')?.value === 'new'");
  await cdp.evaluate(clickText(".transcript-rename button","Cancel"));
  await cdp.evaluate("window.savedProfiles=window.voiceProfiles;window.voiceProfiles=[]");
  await open();
  await toggleVoice();
  await until("document.querySelector('.transcript-rename input[role=switch]').checked");
  assert.equal(await cdp.evaluate("!!document.querySelector('.transcript-rename select')"),false);
  await cdp.evaluate(clickText(".transcript-rename button","Save"));
  await until("!document.querySelector('.transcript-rename')");
  const enrollment=await cdp.evaluate("window.voiceCalls.find(x=>x.cmd==='known_voice_enroll')");
  assert.equal(enrollment.args.noteId,101);assert.ok(enrollment.args.speakerId);assert.equal(enrollment.args.replaceId,null);
  await cdp.evaluate("window.voiceProfiles=window.savedProfiles");
  await cdp.evaluate(openSettingsScreen("Meetings"));await until("document.body.innerText.includes('Forget voice')");
  await cdp.evaluate(`(()=>{const g=[...document.querySelectorAll('h2')].find(x=>x.textContent==='Known voices').parentElement;g.querySelector('input[type=checkbox]').click();})()`);
  await until("window.voiceEnabled===false");
  assert.equal(await cdp.evaluate("document.body.innerText.includes('Forget voice')"),true);
  await cdp.evaluate(scriptConfirm(true));
  await cdp.evaluate(clickText("button","Forget voice"));await until("!document.body.innerText.includes('Forget voice')");
  assert.deepEqual(await cdp.evaluate(confirmQuestions()),["Forget the voice “Ada”? Its voice data is deleted from this computer, so this person is no longer named automatically in new meetings. Names already saved in notes stay."]);
  assert.equal(await cdp.evaluate("document.documentElement.scrollWidth > innerWidth"),false);
  await cdp.evaluate("[...document.querySelectorAll('h2')].find(x=>x.textContent==='Known voices').scrollIntoView({block:'center'})");
  await cdp.screenshot(resolve(out,"settings.png"));
  console.log("Known voices UI passed: release gate, missing recording, missing turns, explicit enrollment, disable retains profile, forget while off, no overflow.");
} finally {await cdp?.close();await killBrowser(browser.child);}
