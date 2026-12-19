/** KNEG-659. Keyboard routes and title privacy at the minimum and wide dashboard sizes. */
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { delay, waitFor, reload } from "./interactions.mjs";
import { clickText, openNotesEntry, removeFixtureBanner } from "./snippets.mjs";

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
        if(cmd==="activity_snapshot" && state.mode!=="empty"){
          return {...value, records:[{noteId:null, kind:"import", operation:"example",stage:"interrupted",title:"Private fixture upload",updatedAt:"2026-09-01 10:15:00",completed:null,total:null,destination:null}]};
        }
        return value;
      };
    })()`);
    await tabTo(".nav-pills button:first-child");
    await key("Enter",13);
    await ready();
    await wait('document.querySelector(".home-activity").textContent.includes("needs attention")');
    assert.equal(await secret(), true);
    assert.equal(await c.evaluate('state.calls.some(cmd=>["calendar_sync_if_stale","calendar_sync","meeting_start"].includes(cmd))'),false);
    await delay(400);
    await c.screenshot(resolve(out,"home-"+width+".png"));
    if(width===720) {
      for (const w of [720,800,801,900,901,1000,1040,1041,1180,1440,720]) {
        await viewport(w);
        await delay(80);
        const fit=await c.evaluate(`(() => {
          const rect = sel=>document.querySelector(sel).getBoundingClientRect();
          const search=rect(".titlebar-search input"),nav=rect(".nav-pills"),main=document.querySelector(".split-main");
          return {width:search.width, left:search.left-nav.right, over:rect(".window-close").right-innerWidth,scroll:main.scrollWidth-main.clientWidth};
        })()`);
        assert.ok(fit.width>=84 && fit.left>=0 && fit.over<=0 && fit.scroll<=0,"fit at "+w+" "+JSON.stringify(fit));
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
    await go("Home"); await ready();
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
