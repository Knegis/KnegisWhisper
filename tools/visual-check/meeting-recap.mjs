/** KNEG-657. Saved receipt, progress, evidence, corrections and retry with synthetic fixtures. */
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
  const open = async (width, mode) => {
    await c.send("Emulation.setDeviceMetricsOverride", { width, height:width===720?550:796, deviceScaleFactor:1, mobile:false });
    await reload(c);
    await wait('Boolean(window.kw && document.querySelector(".app-titlebar"))');
    await c.evaluate(removeFixtureBanner());
    await go("Meetings");
    await c.evaluate(`(() => {
      const mode=${JSON.stringify(mode)};
      const real=window.__TAURI_INTERNALS__.invoke;
      window.fixture={id:0,changes:[],calls:[],copy:[],status:"processing",content:null,edited:false,outdated:false,revision:0};
      Object.defineProperty(navigator,"clipboard",{value:{writeText:async text=>fixture.copy.push(text)}});
      window.showRecap=(update) => {Object.assign(fixture,update);document.dispatchEvent(new Event('visibilitychange'));};
      window.__TAURI_INTERNALS__.invoke=async (cmd,args,opt)=>{
        if(cmd==="meeting_stop"){
          const outcome=await real(cmd,args,opt);
          fixture.id=outcome.noteId;
          if(mode==="off") fixture.status=null;
          return outcome;
        }
        if(cmd==="summary_settings_get") return {...await real(cmd,args,opt),enabled:mode!=="off"};
        if(cmd==="summary_readiness_get") return {state:"ready"};
        if(cmd.startsWith("note_summary_")&&args.id===fixture.id) {
          fixture.calls.push(cmd);
          if(cmd==="note_summary_update"){
            if(args.revision!==fixture.revision)throw Error("conflict");
            fixture.changes.push(args.content);
            fixture.content=args.content;fixture.revision++;fixture.edited=true;
          }
          if(cmd==="note_summary_generate"){
            if(!fixture.edited)throw Error("unexpected generation");
            fixture.status="failed";
          }
          return { noteId:args.id, revision:fixture.revision, edited:fixture.edited, legacy:false, outdated:fixture.outdated, content:fixture.content, references:[{id:"s0",rowIndex:0},{id:"s1",rowIndex:1}], topics:[], language:"en", model:"fixture", generatedAt:null, status:fixture.status, completed:0,total:3,error:fixture.status==="failed"?"Synthetic failure":null };
        }
        return real(cmd,args,opt);
      };
      kw.liveLanguage("meeting:local","en",mode==="off");
      kw.meetingState("recording"); return true;
    })()`);
    await wait('Boolean(document.querySelector(".glass-action-signal"))');
    await click(".glass-action-signal");
    await wait('document.querySelector(".recap-receipt")?.textContent.includes("Note saved")');
  };
  const publish = async data => c.evaluate(`showRecap(${JSON.stringify(data)}); true`);
  const content="## Decisions\\n\\n- Release the signed installer [0:10](#summary-source-s1)\\n\\n## Action items\\n\\n- Publish the installer · **Owner** Anna · **Due** Friday [0:04](#summary-source-s0)\\n- Review the rollout [0:10](#summary-source-s1)".replaceAll("\\n","\n");
  await open(720,"off");
  await wait('document.querySelector(".meeting-recap")?.textContent.includes("summaries are off")');
  assert.match(await c.evaluate('document.querySelector(".recap-receipt").textContent'),/deleted/);
  assert.equal(await c.evaluate('fixture.calls.includes("note_summary_generate")'),false);
  results.push("deleted audio, disabled summaries and no generation");
  for (const width of [720,1280]) {
    await open(width,"ready");
    await wait('document.querySelector(".meeting-recap")?.textContent.includes("part 1 of 2")');
    await publish({status:"succeeded",content,revision:1});
    await wait('document.querySelectorAll(".meeting-recap .recap-source").length===3');
    assert.equal(await c.evaluate('document.querySelectorAll(".recap-group dd").length'),2);
    assert.equal(await c.evaluate('document.querySelectorAll(".recap-group li")[2].querySelectorAll("dd").length'),0);
    await c.evaluate('document.querySelector(".meeting-recap").scrollIntoView({block:"center"}); true');
    await delay(350);
    await c.screenshot(resolve(out,"recap-"+width+".png"));
    if(width===720){
      await click(".meeting-recap .recap-source");
      await wait('document.querySelector(".transcript-line-selected")?.textContent.includes("installer")');
      results.push("source button opened the cited transcript row");
    }else{
      await c.evaluate('fixture.outdated=true; true');
      await click(".meeting-recap .recap-source");
      await wait('!document.querySelector(".meeting-recap .recap-source")');
      await publish({status:"failed",content:content.replace("Anna","Maya"),edited:true,outdated:false,revision:2});
      await wait('document.querySelector(".meeting-recap")?.textContent.includes("Maya")');
      await click(".recap-review button");
      await wait('document.querySelector(".summary-pane .ProseMirror")?.textContent.includes("Maya")');
      await wait('document.activeElement?.textContent==="Retry summary"');
      await key("Enter",13);
      await wait('Boolean(document.querySelector("dialog[open] .primary"))');
      await click("dialog[open] .primary");
      await wait('fixture.calls.includes("note_summary_generate") && !document.querySelector("[data-summary-action]").disabled');
      assert.equal(await c.evaluate('document.querySelector(".summary-pane .ProseMirror").textContent.includes("Maya")'),true);
      // Correct an assignee in the same rich-text document that will be copied.
      await c.evaluate(`(() => {
        const box=document.querySelector(".summary-pane .ProseMirror");
        box.focus();
        const walk=document.createTreeWalker(box,NodeFilter.SHOW_TEXT);
        let text;
        while((text=walk.nextNode())&&!text.textContent.includes("Maya")){}
        const start=text.textContent.indexOf("Maya");
        const selection=window.getSelection();
        selection.setBaseAndExtent(text,start,text,start+4);
        return true;
      })()`);
      await delay(120);
      await c.send("Input.insertText", {text:"Priya"});
      await wait('document.querySelector(".summary-pane .ProseMirror").textContent.includes("Priya")');
      await c.evaluate(clickText(".summary-pane button","Copy"));
      await wait('fixture.copy.length===1');
      assert.match(await c.evaluate('fixture.copy[0]'),/Priya/);
      assert.equal(await c.evaluate('fixture.copy[0]===fixture.changes.at(-1)'),true);
      await click(".recap-preview summary");
      await wait('document.querySelector(".recap-preview dd")?.textContent==="Priya"');
      results.push("stale source rejected, corrected summary kept on failed retry, exact copy reviewed");
    }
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
