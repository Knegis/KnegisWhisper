/** KNEG-659, KNEG-700. Keyboard routes, Activity and title privacy at minimum and wide sizes. */
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { delay, waitFor, reload } from "./interactions.mjs";
import { clickText, removeFixtureBanner } from "./snippets.mjs";

const options = parseShellArgs(process.argv.slice(2)), out = resolve(options.out);
await mkdir(out, { recursive: true });
const browser = await launchEdge({ ...options, out });
const c = await connectCdp(browser.target.webSocketDebuggerUrl);
const results = [];
const go = name => c.evaluate(clickText("button.nav-pill", name));
const wait = expression => waitFor(c, expression);
const click = selector => c.evaluate(`document.querySelector(${JSON.stringify(selector)}).click()`);
const key = async (key, windowsVirtualKeyCode) => {
  for (const type of ["keyDown", "keyUp"]) {
    const text = type === "keyDown" && key === "Enter" ? "\r" : undefined;
    await c.send("Input.dispatchKeyEvent", { type, key, code: key, windowsVirtualKeyCode, text });
  }
};
try {
  await c.send("Page.enable");
  await c.send("Emulation.setFocusEmulationEnabled", { enabled: true });
  const viewport = width => c.send("Emulation.setDeviceMetricsOverride", { width, height:width<=900?520:800, deviceScaleFactor:1, mobile:false });
  const ready = () => wait('Boolean(document.querySelector(".home-privacy-toggle") && document.querySelector(".home-note"))');
  const tabTo = async selector => {
    for(let i=0;i<16;i++) {
      if(await c.evaluate('document.activeElement?.matches('+JSON.stringify(selector)+')')) return;
      await key("Tab",9);
    }
    throw Error("Tab could not reach "+selector);
  };
  const secret = () => c.evaluate('document.querySelector(".home-view")?.outerHTML.includes("Private fixture")');
  const checkFit = async width => {
    const fit = await c.evaluate(`(() => {
      const rect = sel=>document.querySelector(sel).getBoundingClientRect();
      const field=document.querySelector(".titlebar-search input"), search=field.getBoundingClientRect();
      const main=document.querySelector(".split-main"), style=getComputedStyle(field);
      const font=getComputedStyle(field,"::placeholder"), ctx=document.createElement("canvas").getContext("2d");
      ctx.font=font.fontWeight+" "+font.fontSize+" "+font.fontFamily;
      const space=search.width-parseFloat(style.paddingLeft)-parseFloat(style.paddingRight);
      return {hint:space-ctx.measureText(field.placeholder).width, left:search.left-rect(".nav-pills").right,
        right:rect(".app-titlebar-end .nav-pill").left-search.right,
        over:rect(".window-close").right-innerWidth,scroll:main.scrollWidth-main.clientWidth};
    })()`);
    assert.ok(fit.hint>=0 && fit.left>=0 && fit.right>=0 && fit.over<=0 && fit.scroll<=0,"fit at "+width+" "+JSON.stringify(fit));
  };
  for(const width of [720,1280]) {
    await viewport(width);
    await reload(c);
    await wait('Boolean(window.kw && document.querySelector(".app-titlebar"))');
    await c.evaluate(removeFixtureBanner());
    await wait('Boolean(document.querySelector(".nav-pill[aria-current=page]")?.textContent === "Dictation")');
    await c.evaluate(`(() => {
      const real=window.__TAURI_INTERNALS__.invoke;
      window.state={mode:"ready",calls:[]};
      window.__TAURI_INTERNALS__.invoke=async(cmd,args)=>{
        state.calls.push(cmd);
        if (cmd==="home_titles_hidden" && state.mode==="unknown") throw Error("private backend error");
        if (cmd==="notes_list_summaries" && state.mode==="empty") return [];
        if (cmd==="activity_snapshot" && state.mode==="read-failure") throw Error("Private fixture read failure");
        if (cmd==="folder_share_status" && state.mode==="partial") throw Error("Private fixture share failure");
        const value=await real(cmd,args);
        if(cmd==="meeting_status" && state.mode==="live") return {...value,state:"recording"};
        if(cmd==="notes_list_summaries" && document.querySelector(".home-view")){
          return value.map((row,i)=>({...row,title:i===0 ? "Private fixture note" : row.title}));
        }
        if(cmd==="calendar_upcoming"){
          if(state.mode==="offline")throw Error("Private fixture error");
          if(state.mode==="empty")return {...value,providers:[]};
          return {...value, events:value.events.map((row,i)=>({...row,title:i===0?"Private fixture meeting":row.title}))};
        }
        if(cmd==="activity_snapshot"){
          const item={noteId:null, kind:"import", operation:"example",stage:"interrupted",title:"Private fixture upload",updatedAt:"2026-09-01 10:15:00",completed:null,total:null,destination:null};
          if(state.mode==="empty")return {...value,records:[]};
          if(state.mode==="recent")return {...value,records:[{...item,noteId:101,stage:"succeeded"}]};
          if(state.mode==="running")return {...value,records:["a","b"].map(operation=>({...item,operation,stage:"transcribing"}))};
          return {...value,records:[item]};
        }
        return value;
      };
    })()`);
    await tabTo(".nav-pills button:first-child");
    await key("Enter",13);
    await ready();
    await wait('document.querySelector(".home-activity strong")?.textContent==="1 import to retry"');
    assert.deepEqual(await c.evaluate('[...document.querySelectorAll(".nav-pills button")].map(b=>b.textContent.trim())'),
      ["Home","Dictation","Meetings","Notes"]);
    assert.equal(await secret(), true);
    assert.equal(await c.evaluate('state.calls.some(cmd=>["calendar_sync_if_stale","calendar_sync","meeting_start"].includes(cmd))'),false);
    await delay(400);
    await c.screenshot(resolve(out,"home-"+width+".png"));
    if(width===720) {
      for (const w of [720,760,761,800,801,900,901,1000,1040,1041,1100,1101,1180,1440,720]) {
        await viewport(w);
        await delay(80);
        await checkFit(w);
      }
    }
    await tabTo(".home-task");
    await key("Enter",13);
    await wait('Boolean(document.querySelector("[data-surface=\'dictation.task\']"))');
    await go("Home"); await ready();
    await tabTo(".home-task:last-child");
    await key("Enter",13);
    await wait('Boolean(document.querySelector("[data-surface=\'meetings.record\']"))');
    await go("Home"); await ready();
    await tabTo(".home-activity");
    await key("Enter",13);
    await wait('Boolean(document.querySelector(".activity-view"))');
    assert.equal(await c.evaluate('document.activeElement===document.querySelector(".split-main h1") && document.activeElement.textContent==="Activity"'),true);
    assert.equal(await c.evaluate('document.querySelector(".nav-pill[aria-current=page]").textContent'),"Home");
    await click('[aria-label="Go back"]'); await ready();
    await click('[aria-label="Go forward"]');
    await wait('Boolean(document.querySelector(".activity-view"))');
    await go("Home"); await ready();
    // Keep the live region mounted as the same work changes state.
    await c.evaluate('state.status=document.querySelector(".home-activity-slot[role=status][aria-atomic=true]");true');
    const update = mode => c.evaluate(`state.mode=${JSON.stringify(mode)};window.dispatchEvent(new Event("focus"));true`);
    await update("running");
    await wait('state.status?.isConnected && state.status.innerText.includes("Transcribing 2 recordings")');
    assert.equal(await c.evaluate('state.status.outerHTML.includes("Private fixture")'),false);
    const {root} = await c.send("DOM.getDocument");
    const {nodeId} = await c.send("DOM.querySelector", {nodeId:root.nodeId, selector:".home-activity-slot"});
    const {nodes:[region]} = await c.send("Accessibility.getPartialAXTree", {nodeId, fetchRelatives:false});
    assert.equal(region.role.value,"status");
    assert.equal(region.properties.find(p=>p.name==="live")?.value.value,"polite");
    assert.equal(region.properties.find(p=>p.name==="atomic")?.value.value,true);
    await c.screenshot(resolve(out,"running-"+width+".png"));
    await update("partial");
    await wait('Boolean(state.status.querySelector(".home-activity-error button"))');
    assert.match(await c.evaluate("state.status.innerText"),/1 import to retry/);
    await c.evaluate('state.mode="read-failure"');
    await click(".home-activity-error button");
    await wait('state.status.innerText.includes("Couldn’t load activity")');
    assert.equal(await c.evaluate('state.status.outerHTML.includes("Private fixture") || !!state.status.querySelector(".home-activity")'),false);
    await c.screenshot(resolve(out,"failure-retry-"+width+".png"));
    await c.evaluate('state.mode="recent"');
    await tabTo(".home-activity-error button");
    await key("Enter",13);
    await wait('state.status.innerText.trim()==="Recent activity"');
    await c.screenshot(resolve(out,"recent-"+width+".png"));
    await tabTo(".home-recent-activity");
    await key("Enter",13);
    await wait('Boolean(document.querySelector("#activity-recent"))');
    await update("ready");
    await go("Home"); await ready();
    results.push(width+"px Home links, focus and history, live progress, partial and failed reads, keyboard retry and recent results");
    await tabTo(".home-note");
    const id=await c.evaluate('(async()=> (await window.__TAURI_INTERNALS__.invoke("notes_list_summaries",{limit:5}))[0].id)()');
    await key("Enter",13);
    await wait('Boolean(document.querySelector("#note-detail-'+id+' .note-title:enabled"))');
    await click('[aria-label="Go back"]'); await ready();
    await click(".home-privacy-toggle");
    await wait('document.querySelector(".home-privacy-toggle")?.textContent==="Show titles"');
    assert.equal(await secret(), false);
    await go("Dictation"); await go("Home"); await ready();
    assert.equal(await secret(),false);
    await click(".home-privacy-toggle");
    await wait('document.querySelector(".home-privacy-toggle")?.textContent==="Hide titles"');
    assert.equal(await secret(),true);
    await c.evaluate('state.mode="live"; window.dispatchEvent(new CustomEvent("meeting-state",{detail:"recording"}));true');
    await wait('document.querySelector(".home-task:last-child")?.textContent.includes("Return to meeting")');
    assert.equal(await secret(),false);
    await wait('Boolean(document.querySelector(".nav-pill-dot"))');
    await checkFit(width);
    await c.screenshot(resolve(out,"private-"+width+".png"));
    await c.evaluate('state.mode="ready"; window.dispatchEvent(new CustomEvent("meeting-state",{detail:"idle"}));true');
    await ready();
    assert.equal(await secret(),false, "Stop does not automatically reveal titles on a shared screen");
    await click(".home-privacy-toggle");
    await wait('document.querySelector(".home-privacy-toggle")?.textContent==="Hide titles"');
    assert.equal(await secret(),true);
    await c.evaluate('state.mode="unknown";true');
    await go("Dictation"); await go("Home");
    await wait('Boolean(document.querySelector(".home-privacy [role=alert]"))');
    assert.equal(await secret(),false);
    await go("Dictation"); await c.evaluate('state.mode="empty"'); await go("Home");
    await wait('Boolean(document.querySelector(".home-view")?.innerText.includes("Notes you write"))');
    await tabTo(".home-privacy-toggle");
    assert.equal(await c.evaluate('document.querySelector(".home-activity-slot").childElementCount'),0);
    await delay(400);
    await c.screenshot(resolve(out,"empty-"+width+".png"));
    assert.equal(await c.evaluate('Boolean(document.querySelector("#home-upcoming"))'),false);
    await go("Dictation"); await c.evaluate('state.mode="offline"'); await go("Home"); await ready();
    await wait('Boolean(document.querySelector(".home-view")?.innerText.includes("check your calendar"))');
    assert.equal(await c.evaluate('Boolean(document.querySelector("#home-upcoming"))'),false);
    results.push(width+"px keyboard links, history, privacy on reopen and during recording, empty profile, disconnected and offline calendar");
  }
  await writeFile(resolve(out, "results.json"), JSON.stringify(results, null, 2));
  console.log(results.join("\n"));
} catch (error) {
  console.error(results, await c.evaluate("document.body.innerText.slice(0, 680)"));
  await c.screenshot(resolve(out, "failure.png"));
  throw error;
} finally {
  await c.close();
  await killBrowser(browser.child);
}
