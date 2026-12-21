/** KNEG-696. Correcting a saved meeting in Notes, with a timed candidate and a lost acceptance reply. */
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
  const { openNotesEntry } = await import("./snippets.mjs");
  const widths = [720, 1280];
  await c.send("Page.enable");
  for (const width of widths) {
    await c.send("Emulation.setDeviceMetricsOverride", { width, height: width === 720 ? 550 : 790, deviceScaleFactor: 1, mobile: false });
    await reload(c);
    await wait('Boolean(window.kw && document.querySelector(".app-titlebar"))');
    await c.evaluate(removeFixtureBanner());
    await c.evaluate(`(() => {
      const invoke=window.__TAURI_INTERNALS__.invoke;
      window.trace=[];
      window.job=null;
      window.missing=true;
      window.__TAURI_INTERNALS__.invoke=async (command,args) => {
        if (command.startsWith("meeting_recognition_")) trace.push({command,args});
        if (command==="meeting_recognition_status") return {job,unavailable:missing?"The recording was deleted.":null,deleteAfter:false};
        if (command==="meeting_recognition_start"){
          window.job={operation:"op-"+trace.length,stage:"processing",language:args.language,model:args.model,reason:null,deleteAfter:false};
          return job.operation;
        }
        if (command==="meeting_recognition_cancel"){window.job.stage="cancelled";return;}
        if (command==="activity_snapshot" && job) return {meeting:"idle",finalisation:{revision:1,progress:null},
          records:[{kind:"recognition",stage:job.stage,operation:job.operation,noteId:101,title:"Weekly sync",destination:job.language,completed:null,total:null,updatedAt:"2026-09-01 09:00:00"}]};
        if (command==="meeting_recognition_review") return { total:21, rows:Array.from({length:args.offset===0?20:1}, (_,i)=>({start:(args.offset+i)*4,text:"Vi ses på fredag "+(args.offset+i+1)})) };
        if (command==="meeting_recognition_accept"){
          if (!args.confirmed || args.operation!==job.operation) throw Error("not approved");
          job.stage="succeeded";
          throw Error("response lost after commit");
        }
        return invoke(command,args);
      };
    })()`);
    const status = text => wait('Boolean(document.querySelector(".correction-dialog")?.innerText.includes(' + JSON.stringify(text) + '))');
    await go("Notes");
    await wait('Boolean(document.querySelector(".notes-entry"))');
    await c.evaluate(openNotesEntry("Weekly sync — platform"));
    await wait('Boolean(document.querySelector("#note-detail-101 .note-correction"))');
    const before = await c.evaluate('document.querySelector(".note-title").value');
    await click(".note-correction");
    await status("recording was deleted");
    assert.equal(await c.evaluate('document.querySelector(".correction-dialog .primary")'),null);
    await key("Escape",27);
    await wait('!document.querySelector(".correction-dialog")');
    await c.evaluate('window.missing=false; document.querySelector(".note-correction").focus()');
    await key("Enter",13);
    await wait('Boolean(document.querySelector(".correction-dialog select"))');
    await status("doesn’t translate");
    assert.equal(await c.evaluate('document.querySelector(".correction-dialog .primary").disabled'),true);
    await c.evaluate(`(() => {const language=document.querySelector(".correction-dialog select");language.value="sv";language.dispatchEvent(new Event("change",{bubbles:true}));})()`);
    await click(".correction-dialog .primary");
    await status("Recognizing Swedish");
    await click(".correction-dialog .secondary");
    await status("cancelled");
    assert.equal(await c.evaluate('trace.some(x=>x.command==="meeting_recognition_accept")'),false);
    await click(".correction-dialog .primary");
    await status("Recognizing Swedish");
    await click(".correction-heading button");
    await c.evaluate('job.stage="ready"');
    await go("Home");
    await wait('document.querySelector(".home-activity strong")?.textContent==="1 transcript to review"');
    await click(".home-activity");
    await wait('Boolean(document.querySelector(".activity-row button"))');
    await click(".activity-row button");
    await status("Vi ses på fredag 1");
    assert.equal(await c.evaluate('document.querySelector(".correction-dialog .primary").disabled'),true);
    await click(".correction-nav button:last-child");
    await status("Vi ses på fredag 21");
    await delay(250);
    assert.ok(await c.evaluate('document.querySelector(".correction-dialog").scrollWidth <= document.querySelector(".correction-dialog").clientWidth'));
    await c.screenshot(resolve(out,"review-"+width+".png"));
    await click(".correction-confirm input");
    await click(".correction-dialog .primary");
    await status("Transcript replaced");
    assert.equal(await c.evaluate('trace.filter(x=>x.command==="meeting_recognition_accept").length'),1);
    assert.equal(await c.evaluate('document.querySelector(".note-title").value'),before);
    await key("Escape",27);
    await wait('!document.querySelector(".correction-dialog")');
    results.push(width+"px missing audio, mandatory language choice, cancellation, Activity review, paging, confirmation, lost-reply recovery");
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
