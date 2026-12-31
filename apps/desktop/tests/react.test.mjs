import test, { after, before, afterEach } from "node:test";
import assert from "node:assert/strict";
import { JSDOM } from "jsdom";
import { createServer } from "vite";
import { act, createElement as h, StrictMode } from "react";
import { mockIPC, mockWindows, clearMocks } from "@tauri-apps/api/mocks";

let vite, dom, root, host, createRoot;
before(async () => {
  dom = new JSDOM("<div id='root'></div>", { url: "http://localhost", pretendToBeVisual: true });
  for (const key of ["window", "document", "HTMLElement", "Node", "Event", "CustomEvent", "MutationObserver", "localStorage"]) {
    globalThis[key] = dom.window[key];
  }
  globalThis.requestAnimationFrame = window.requestAnimationFrame.bind(window);
  globalThis.cancelAnimationFrame = window.cancelAnimationFrame.bind(window);
  // Milkdown can remove its last event listeners asynchronously after unmount.
  for (const key of ["addEventListener", "removeEventListener", "dispatchEvent"]) globalThis[key] = window[key].bind(window);
  // React DOM detects native text input events at import time.
  ({ createRoot } = await import("react-dom/client"));
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  host = document.querySelector("#root");
  vite = await createServer({
    configFile: false, appType: "custom", logLevel: "silent",
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true }, esbuild: { jsx: "automatic" },
  });
});
async function mount(Component, props = {}) {
  root = createRoot(host);
  await act(async () => root.render(h(Component, props)));
}
afterEach(async () => {
  if (root) await act(async () => root.unmount());
  root = undefined;
  clearMocks();
});
after(async () => { await vite?.close(); dom?.window.close(); });

/** A meeting under way in the dev fixtures. The function it returns changes the status and tells the windows. */
async function runningMeeting(t, status = {}) {
  const { installDevFixtures } = await vite.ssrLoadModule("/src/lib/devFixtures.ts");
  const { emit } = await import("@tauri-apps/api/event");
  t.mock.method(console, "info", () => {});
  installDevFixtures();
  t.after(() => {
    document.querySelector("[data-dev-fixtures]")?.remove();
    delete globalThis.kw;
  });
  const bridge = window.__TAURI_INTERNALS__;
  const original = bridge.invoke;
  // 65 seconds: a clock read a moment before the status still says 1:0x.
  let live = { state: "recording", sessionId: "20260901-101500-3f2a9c1e", elapsedSeconds: 65, ...status };
  bridge.invoke = async (command, ...args) => {
    const answer = await original(command, ...args);
    return command === "meeting_status" ? { ...answer, ...live } : answer;
  };
  return change => act(async () => {
    live = { ...live, ...change };
    await emit("meeting-plan-changed", null);
  });
}

test("a successful retry clears the read error without erasing a failed mutation", async () => {
  const { useRefresh } = await vite.ssrLoadModule("/src/lib/useRefresh.ts");
  let api, fail = true;
  const load = async () => { if (fail) throw Error("offline"); return "loaded"; };
  function Probe() {
    api = useRefresh(load);
    return h("div", null, api.error ?? api.data);
  }
  await mount(Probe);
  assert.equal(host.textContent, "offline");
  fail = false;
  await act(api.reload);
  assert.equal(host.textContent, "loaded");
  await act(() => api.guard(async () => { throw Error("write failed"); }));
  await act(api.reload);
  assert.equal(host.textContent, "write failed");
});

test("a change that failed half way is read again (KNEG-726)", async () => {
  const { useRefresh } = await vite.ssrLoadModule("/src/lib/useRefresh.ts");
  let api, stored = "off";
  const load = async () => stored;
  function Probe() {
    api = useRefresh(load);
    return h("div", null, `${api.data} ${api.error ?? ""}`);
  }
  await mount(Probe);
  await act(() => api.guard(async () => { stored = "half"; throw Error("write failed"); }));
  assert.equal(host.textContent, "half write failed");
});

test("health polling uses the lightweight command and clears the timer on unmount", async t => {
  const { LocalServerHealth } = await vite.ssrLoadModule("/src/components/LocalServerHealth.tsx");
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const calls = [];
  mockIPC(cmd => {
    calls.push(cmd);
    return { runtimeMessage: "Synthetic ready", runtime: { state: "ready", port: 8191 } };
  });
  await mount(LocalServerHealth);
  assert.match(host.textContent, /Synthetic ready/);
  assert.deepEqual(calls, ["local_server_health"]);
  await act(async () => t.mock.timers.tick(2000));
  assert.deepEqual(calls, ["local_server_health", "local_server_health"]);
  await act(async () => root.unmount());
  root = undefined;
  await act(async () => t.mock.timers.tick(4000));
  assert.equal(calls.length, 2);
});

test("Home retries Activity in place, keeps privacy available and opens work without starting it", async () => {
  mockWindows("main");
  let unavailable = true;
  const visits = [], calls = [];
  mockIPC(command => {
    calls.push(command);
    if (command === "meeting_status") return { state: "idle" };
    if (command === "home_titles_hidden") return true;
    if (command === "notes_list_summaries" || command === "meeting_recoverable_recordings") return [];
    if (command === "calendar_upcoming") return { providers: [], events: [] };
    if (command === "hotkeys") return { bindings: [], registrations: [] };
    if (command === "folder_share_status") return null;
    if (command === "activity_snapshot") {
      if (unavailable) throw Error("Private read failure");
      return { meeting: "idle", finalisation: { revision: 1, progress: null },
        records: [{ kind: "import", stage: "interrupted", title: "Private file.wav" }] };
    }
    throw Error("Unexpected command");
  }, { shouldMockEvents: true });
  const { Home } = await vite.ssrLoadModule("/src/views/Home.tsx");
  await mount(Home, { onGoTo: view => visits.push(view) });
  const status = host.querySelector(".home-activity-slot[role=status]");
  assert.match(status.textContent, /Couldn’t load activity/);
  assert.doesNotMatch(status.textContent, /Private/);
  assert.equal(host.querySelector(".home-privacy-toggle").textContent, "Show titles");
  unavailable = false;
  await act(async () => status.querySelector("button").click());
  assert.match(status.textContent, /1 import to retry/);
  assert.doesNotMatch(status.textContent, /Private|Try again/);
  calls.length = 0;
  await act(async () => status.querySelector("button").click());
  assert.deepEqual(visits, ["activity"]);
  assert.deepEqual(calls, []);
});

test("Dictation keeps Stop and Retry available during a partial read failure", async () => {
  mockWindows("main");
  mockIPC(cmd => {
    if (cmd === "dictation_state") return "recording";
    if (cmd === "history") return [];
    throw Error("synthetic read failure");
  }, { shouldMockEvents: true });
  const { DictationView } = await vite.ssrLoadModule("/src/views/Dictation.tsx");
  await mount(DictationView, { onGoTo: () => {} });
  assert.match(host.textContent, /Stop and transcribe/);
  assert.match(host.textContent, /Discard/);
  assert.match(host.textContent, /Retry/);
});

test("Dictation keeps the last route read-only across a provider outage and recovers on retry", async t => {
  const { installDevFixtures } = await vite.ssrLoadModule("/src/lib/devFixtures.ts");
  const { emit } = await import("@tauri-apps/api/event");
  const { DictationView } = await vite.ssrLoadModule("/src/views/Dictation.tsx");
  t.mock.method(console, "info", () => {});
  installDevFixtures();
  t.after(() => {
    document.querySelector("[data-dev-fixtures]")?.remove();
    delete globalThis.kw;
  });
  const bridge = window.__TAURI_INTERNALS__;
  const original = bridge.invoke;
  let unavailable;
  bridge.invoke = async (command, ...args) => {
    if (command === unavailable) throw Error("Provider inventory unavailable");
    return original(command, ...args);
  };
  await mount(DictationView, { onGoTo: () => {} });
  const button = label => [...host.querySelectorAll("button")].find(b => b.textContent.trim() === label);
  const start = button("Start dictation");
  assert.ok(start);
  assert.equal(start.disabled, false);
  assert.match(host.textContent, /Swedish/);
  for (const command of ["providers", "dictation_route"]) {
    unavailable = command;
    await act(async () => { await emit("dictation-languages", ["en"]); });
    assert.match(host.textContent, /Showing previous speech settings/);
    assert.match(host.textContent, /Swedish/);
    assert.equal(button("Start dictation").disabled, true);
    unavailable = undefined;
    await act(async () => button("Retry").click());
    assert.doesNotMatch(host.textContent, /Showing previous speech settings/);
    assert.equal(button("Start dictation").disabled, false);
  }
});

test("fixture refusals use the same recovery codes as recording and summary commands", async t => {
  const { installDevFixtures } = await vite.ssrLoadModule("/src/lib/devFixtures.ts");
  const { getNoteSummary, updateNoteSummary, retryNoteRecordingDeletion } = await vite.ssrLoadModule("/src/lib/ipc.ts");
  t.mock.method(console, "info", () => {});
  installDevFixtures();
  t.after(() => {
    document.querySelector("[data-dev-fixtures]")?.remove();
    delete globalThis.kw;
  });
  await assert.rejects(getNoteSummary(-1), { code: "missing" });
  await assert.rejects(updateNoteSummary(-1, 0, "Draft"), { code: "missing", recovery: "copy", unchanged: true });
  await assert.rejects(retryNoteRecordingDeletion(-1), { code: "rejected", recovery: "retry", unchanged: true });
});

test("a microphone refusal remains actionable after translation", async () => {
  mockWindows("main");
  mockIPC(command => {
    if (command === "microphone_check") throw { code: "busy", message: "Vänta tills mötet är slut." };
    if (command === "input_devices") return [];
    return null;
  });
  const { useMicrophone } = await vite.ssrLoadModule("/src/lib/useMicrophone.ts");
  let audio;
  function Probe() { audio = useMicrophone(0); return null; }
  await mount(Probe);
  await act(async () => audio.testMicrophone());
  assert.equal(audio.check.state, "failed");
  assert.equal(audio.check.refusal, "Vänta tills mötet är slut.");
});

test("an older read cannot erase a newer success or reintroduce a stale error", async () => {
  const { useRefresh } = await vite.ssrLoadModule("/src/lib/useRefresh.ts");
  const pending = [];
  const load = () => new Promise((resolve, reject) => pending.push({ resolve, reject }));
  let api;
  function Probe() {
    api = useRefresh(load);
    return h("div", null, api.error ?? api.data);
  }
  await mount(Probe);
  let latest;
  await act(async () => { latest = api.reload(); });
  await act(async () => { pending[1].resolve("newest"); await latest; });
  await act(async () => { pending[0].reject(Error("late")); });
  assert.equal(host.textContent, "newest");
});

test("autosave serializes queued patches and keeps the newest text", async () => {
  const { useAutosave } = await vite.ssrLoadModule("/src/lib/useAutosave.ts");
  const saved = [];
  const pending = Promise.withResolvers();
  let api;
  function Probe() {
    api = useAutosave({ delayMs: 30000, save: async patch => {
      saved.push(patch);
      if (saved.length === 1) await pending.promise;
    } });
    return h("div", null, api.status);
  }
  await mount(Probe);
  let flushed;
  await act(async () => {
    api.schedule({ content: "first" });
    flushed = api.flush();
    api.schedule({ title: "title", content: "second" });
    api.schedule({ content: "latest" });
  });
  assert.deepEqual(saved, [{ content: "first" }]);
  assert.ok(api.hasPending());
  await act(async () => { pending.resolve(); await flushed; });
  assert.deepEqual(saved, [{ content: "first" }, { title: "title", content: "latest" }]);
  assert.equal(api.hasPending(), false);
  assert.equal(host.textContent, "saved");
});

test("reload and note selection keep input accepted during the read in the mounted editors", async t => {
  // Use Milkdown's real document updates and the fixture IPC, without a window or an audio device.
  const globals = {
    ResizeObserver: class { observe() {} unobserve() {} disconnect() {} },
    ...Object.fromEntries(["getComputedStyle", "getSelection"]
      .map(key => [key, window[key].bind(window)])),
    ...Object.fromEntries(["Element", "DOMParser", "ShadowRoot", "HTMLTextAreaElement", "HTMLInputElement", "HTMLDivElement",
      "HTMLButtonElement", "Document", "NodeFilter", "DOMRect", "Text", "Range", "MouseEvent", "KeyboardEvent", "SVGElement"].map(key => [key, window[key]])),
  };
  const existing = Object.getOwnPropertyDescriptors(globalThis);
  Object.assign(globalThis, globals);
  window.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  HTMLElement.prototype.scrollIntoView = () => {};
  window.Range.prototype.getClientRects = () => [];
  window.Range.prototype.getBoundingClientRect = () => new window.DOMRect();
  t.mock.method(window.HTMLMediaElement.prototype, "pause", () => {});
  t.mock.method(console, "info", () => {});
  const { installDevFixtures } = await vite.ssrLoadModule("/src/lib/devFixtures.ts");
  installDevFixtures();
  t.after(async () => {
    if (root) await act(async () => root.unmount());
    root = undefined;
    document.querySelector("[data-dev-fixtures]")?.remove();
    delete globalThis.kw;
    delete window.matchMedia;
    delete HTMLElement.prototype.scrollIntoView;
    delete window.Range.prototype.getClientRects;
    delete window.Range.prototype.getBoundingClientRect;
    for (const key of Object.keys(globals)) {
      if (existing[key]) Object.defineProperty(globalThis, key, existing[key]);
      else delete globalThis[key];
    }
  });
  const bridge = window.__TAURI_INTERNALS__;
  const original = bridge.invoke;
  let hold, refuse = "conflict";
  const listing = Promise.withResolvers();
  let created, moved;
  t.after(async () => {
    if (moved) await original("notes_restore", { id: moved });
    if (created) {
      await original("notes_trash", { id: created });
      await original("notes_delete_forever", { id: created });
    }
  });
  const writes = [];
  bridge.invoke = async (command, args, ...rest) => {
    if (command === "folder_share_status") return null;
    if (command === "notes_list_summaries") await listing.promise;
    if (command === "notes_create") {
      created = await original(command, args);
      return created;
    }
    if (command === "notes_trash") moved = args.id;
    if (command === "notes_get" && hold) {
      const gate = hold;
      hold = null;
      await gate.promise;
    }
    if (command === "notes_update" || command === "note_summary_update") {
      if (refuse) throw { code: refuse, message: "Synthetic refusal" };
      writes.push(args.request ?? args);
      if (command === "notes_update") return true;
      const summary = await original("note_summary_get", { id: args.id });
      return { ...summary, content: args.content, revision: summary.revision + 1 };
    }
    return original(command, args, ...rest);
  };
  const { Notes } = await vite.ssrLoadModule("/src/views/Notes.tsx");
  const title = () => host.querySelector(".note-title");
  // An untouched first editor can mount between two external requests.
  await mount(Notes, { openRequest: { id: 102, transcriptRow: null } });
  const latest = hold = Promise.withResolvers();
  await act(async () => root.render(h(Notes, { openRequest: { id: 101, transcriptRow: null } })));
  await act(async () => listing.resolve());
  assert.match(title().value, /Customer call/);
  await act(async () => latest.resolve());
  assert.match(title().value, /Weekly sync/);
  const editor = part => host.querySelectorAll(".ProseMirror")[part === "body" ? 0 : 1];
  const edit = (part, text) => act(async () => {
    if (part === "title") {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(title(), text);
      title().dispatchEvent(new Event("input", { bubbles: true }));
    } else {
      editor(part).querySelector("p").textContent = text;
    }
  });
  const reload = () => act(async () => [...host.querySelectorAll("button")].find(b => b.textContent === "Reload note").click());
  const select = () => act(async () => host.querySelector(".notes-entry[title^='Roadmap review']").click());
  async function typeDuringRead(open, part) {
    const before = title();
    const gate = hold = Promise.withResolvers();
    await open();
    assert.equal(hold, null);
    const text = `New ${part}`;
    await edit(part, text);
    await act(async () => gate.resolve());
    assert.ok(title() === before, part);
    assert.ok((part === "title" ? title().value : editor(part).textContent).includes(text));
    assert.match(host.querySelector(".notes-notices").textContent, /draft is still open/);
  }

  const stored = title().value;
  await edit("title", "local");
  for (const part of ["title", "body", "summary"]) {
    await select(); // Flush the conflicted draft, leaving Reload available.
    await typeDuringRead(reload, part);
  }
  refuse = "rejected";
  await reload();
  assert.equal(title().value, "New title", "a refused summary save also blocks reload");
  refuse = null;
  await reload();
  assert.equal(title().value, stored);
  assert.match(writes[0].content, /New summary/);

  const target = (await original("notes_list", { limit: 100 })).find(n => n.title.startsWith("Roadmap review"));
  const openRequest = { id: target.id, transcriptRow: null };
  await typeDuringRead(() => act(async () => root.render(h(Notes, { openRequest }))), "title");
  await typeDuringRead(select, "body");
  assert.equal(writes.at(-1).title, "New title");
  refuse = "rejected";
  await select();
  assert.match(editor("body").textContent, /New body/);
  refuse = null;
  await select();
  assert.match(writes.at(-1).content, /New body/);
  assert.match(title().value, /Roadmap review/);

  // A second hit in the open note can still reveal a row. Its editors remain mounted.
  const same = hold = Promise.withResolvers();
  await select();
  await edit("title", "Still here");
  await act(async () => same.resolve());
  assert.equal(title().value, "Still here");
  assert.doesNotMatch(host.querySelector(".notes-notices").textContent, /draft is still open/);

  // Creation and trashing have already committed before the next note is read.
  const click = label => act(async () => [...document.querySelectorAll("button")].find(b => b.textContent.trim().endsWith(label)).click());
  await typeDuringRead(() => click("New note"), "title");
  assert.ok(host.querySelector(".notes-entry[title^='Untitled note']"));
  const roadmap = () => host.querySelector(".notes-entry[title^='Roadmap review']");
  await act(async () => roadmap().dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })));
  await typeDuringRead(() => click("Move to Trash"), "body");
  assert.equal(roadmap(), null);
  assert.ok(host.querySelector(".notes-moved button"));
  await click("Undo");
  assert.ok(roadmap());
  assert.match(editor("body").textContent, /New body/);
});

test("a refusal remains visible even when the message changes language", async () => {
  const { useRefresh } = await vite.ssrLoadModule("/src/lib/useRefresh.ts");
  const { FailureLine } = await vite.ssrLoadModule("/src/components/FailureLine.tsx");
  const { startLocalServer } = await vite.ssrLoadModule("/src/lib/ipc.ts");
  mockIPC(() => { throw { code: "busy", message: "Vänta på mötet." }; });
  let api;
  const load = async () => true;
  function Probe() {
    api = useRefresh(load);
    return api.error ? h(FailureLine, { text: "Technical failure", detail: api.error, refusal: api.refusal }) : null;
  }
  await mount(Probe);
  await act(() => api.guard(() => startLocalServer("test")));
  assert.equal(host.querySelector('[role="alert"]').textContent, "Vänta på mötet.");
});

test("an update result that arrives first is not replaced by the slower read of an older one", async () => {
  // The read and the event race in every window that shows the result (KNEG-607).
  mockWindows("update-notification");
  let answer;
  mockIPC(command => command === "update_check_last"
    ? new Promise(resolve => { answer = resolve; }) : null, { shouldMockEvents: true });
  const { UpdateNotification } = await vite.ssrLoadModule("/src/UpdateNotification.tsx");
  const { emit } = await import("@tauri-apps/api/event");
  await mount(UpdateNotification);
  await act(async () => { await emit("update-check-result", { state: "update-available", current: "0.2.0", latest: "9.9.9", url: "" }); });
  const shown = host.innerHTML;
  assert.match(shown, /9\.9\.9/);
  assert.ok(answer, "the last result was asked for");
  await act(async () => { answer({ state: "up-to-date", current: "0.2.0", latest: "0.2.0" }); });
  assert.equal(host.innerHTML, shown);
});

test("a read started before an effect replay does not replace a newer update result", async t => {
  // StrictMode runs each effect twice in development, so the first run's reads
  // outlive its cleanup (KNEG-607).
  const { installDevFixtures } = await vite.ssrLoadModule("/src/lib/devFixtures.ts");
  const { emit } = await import("@tauri-apps/api/event");
  for (const [name, path] of [
    ["UpdateNotification", "/src/UpdateNotification.tsx"],
    ["DiagnosticsView", "/src/views/Diagnostics.tsx"],
  ]) await t.test(name, async () => {
    installDevFixtures();
    const fixtures = window.__TAURI_INTERNALS__.invoke;
    const diagnostics = await fixtures("diagnostics");
    const reads = [];
    mockIPC((command, args) => command === "update_check_last"
      ? new Promise((resolve, reject) => { reads.push({ resolve, reject }); }) : fixtures(command, args),
    { shouldMockEvents: true });
    const component = (await vite.ssrLoadModule(path))[name];
    await mount(StrictMode, { children: h(component, { diagnostics }) });
    assert.equal(reads.length, 2, "the effect was replayed");
    await act(async () => { await emit("update-check-result", { state: "update-available", current: "0.2.0", latest: "9.9.9", url: "" }); });
    assert.match(host.textContent, /9\.9\.9/);
    await act(async () => { reads[0].resolve({ state: "up-to-date", current: "0.2.0", latest: "0.2.0" }); });
    assert.match(host.textContent, /9\.9\.9/);
    await act(async () => { reads[1].reject(Error("late failure")); });
    assert.match(host.textContent, /9\.9\.9/);
    assert.doesNotMatch(host.textContent, /late failure/);
    await act(async () => root.unmount());
    root = undefined;
    clearMocks();
  });
});

test("the keyboard-accessible meeting control minimizes only the current panel and reports refusal", async () => {
  mockWindows("meeting");
  const calls = [];
  mockIPC((cmd, args) => {
    if (cmd === "meeting_panel_register") return "test-document";
    if (cmd === "meeting_panel_minimize") {
      calls.push(args);
      throw new Error("Wait for the indicator.");
    }
    if (cmd === "meeting_stop") throw new Error("Unexpected stop");
    return null;
  }, { shouldMockEvents: true });
  const { MeetingPanel } = await vite.ssrLoadModule("/src/components/MeetingPanel.tsx");
  const props = {
    stalled: false, session: 7, elapsed: 3, detail: "Microphone", alert: false,
    transcriptAllowed: false, rows: [], initialNotes: null, onProblem: () => {},
    calendarStatus: { sessionId: "test-session" },
  };
  await mount(MeetingPanel, props);
  const button = host.querySelector('button[aria-label="Minimize meeting"]');
  assert.equal(button.tabIndex, 0);
  assert.equal(button.disabled, false);
  assert.equal(button.getAttribute("data-tauri-drag-region"), "false");
  await act(async () => button.click());
  assert.deepEqual(calls, [{ sessionId: "test-session", documentId: "test-document" }]);
  assert.match(host.querySelector('[role="alert"]').textContent, /Wait for the indicator/);
  assert.match(host.textContent, /Stop/);
  await act(async () => root.render(h(MeetingPanel, { ...props, stalled: true })));
  assert.equal(button.disabled, true);
  assert.equal(host.querySelector(".notify-record").disabled, false);
  assert.match(host.querySelector("[data-recording-indicator]").textContent, /Stopped/);
});

test("the next key doesn't hide a meeting window that came back by itself", async () => {
  mockWindows("meeting");
  mockIPC(command => command === "meeting_panel_register" ? "test-document" : null, { shouldMockEvents: true });
  const { MeetingPanel } = await vite.ssrLoadModule("/src/components/MeetingPanel.tsx");
  await mount(MeetingPanel, {
    stalled: false, session: 7, elapsed: 3, detail: "Microphone", alert: false,
    transcriptAllowed: false, rows: [], initialNotes: null, onProblem: () => {},
    calendarStatus: { sessionId: "test-session" },
  });
  const button = host.querySelector('button[aria-label="Minimize meeting"]');
  button.focus();
  await act(async () => button.click());
  assert.equal(host.querySelector('[role="alert"]'), null);
  assert.notEqual(document.activeElement, button);
});

test("updating the floating meeting session cannot leave a previous calendar line beside Stop", async () => {
  mockWindows("meeting");
  mockIPC(() => null, { shouldMockEvents: true });
  const { MeetingPanel } = await vite.ssrLoadModule("/src/components/MeetingPanel.tsx");
  const props = {
    stalled: false, elapsed: 3, detail: "Microphone", alert: false, transcriptAllowed: true,
    rows: [], initialNotes: null, onProblem: () => {},
  };
  const status = (sessionId, title) => ({
    sessionId, state: "recording", calendarChoices: [], plan: { calendar: { title } },
    liveLanguage: { revision: 1, current: "en", requested: null },
  });
  await mount(MeetingPanel, { ...props, session: 8, calendarStatus: status("first", "Previous calendar event") });
  await act(async () => root.render(h(MeetingPanel,
    { ...props, session: 9, calendarStatus: status("second", "Current calendar event") })));
  assert.equal(host.querySelectorAll(".recording-calendar").length, 1);
  assert.doesNotMatch(host.textContent, /Previous calendar event/);
  assert.match(host.textContent, /Current calendar event/);
  assert.equal(host.querySelectorAll(".live-language").length, 1);
});

test("an abandoned meaning search cannot reserve its turn after the next search", async () => {
  mockWindows("main");
  let turn = 0, release, started;
  const waiting = new Promise(resolve => { started = resolve; });
  const requests = [];
  mockIPC((cmd, args) => {
    if (cmd === "semantic_search_reset") {
      if (release) return ++turn;
      return new Promise(resolve => { release = () => resolve(++turn); started(); });
    }
    if (cmd === "semantic_search") requests.push([args.query, args.requestId]);
    return [];
  });
  const { searchByMeaning } = await vite.ssrLoadModule("/src/lib/ipc.ts");
  const first = new AbortController();
  const old = searchByMeaning("old", 5, first.signal);
  await waiting;
  first.abort();
  const fresh = searchByMeaning("fresh");
  await Promise.resolve();
  release();
  await Promise.all([old, fresh]);
  assert.deepEqual(requests, [["fresh", turn]]);
});

test("the title bar cancels superseded meaning searches and keeps word results", async t => {
  mockWindows("main");
  let turn = 0, fire;
  const cancelled = [], searches = [];
  const later = window.setTimeout.bind(window);
  t.mock.method(window, "setTimeout", (fn, delay, ...args) => {
    if (delay !== 180) return later(fn, delay, ...args);
    fire = fn;
    return -1;
  });
  mockIPC((cmd, args) => {
    if (cmd === "settings_get") return true;
    if (cmd === "notes_search") return [{ id: 1, title: "Word result", snippet: args.query, transcriptRow: null }];
    if (cmd === "semantic_search_reset") {
      if (args.previous !== null) cancelled.push(args.previous);
      return ++turn;
    }
    if (cmd === "semantic_search") return new Promise(resolve => searches.push({ ...args, resolve }));
    return null;
  }, { shouldMockEvents: true });
  const { TitleBarSearch } = await vite.ssrLoadModule("/src/components/TitleBarSearch.tsx");
  await mount(TitleBarSearch, { onOpenNote() {}, onOpenMeaningSettings() {} });
  const input = host.querySelector("input");
  const type = text => act(async () => {
    Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value").set.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await type("first");
  await act(async () => fire());
  assert.equal(searches[0].query, "first");
  await type("second");
  assert.deepEqual(cancelled, [searches[0].requestId]);
  await act(async () => fire());
  assert.equal(searches[1].query, "second");
  assert.notEqual(searches[0].requestId, searches[1].requestId);
  const hit = title => [{ title, noteId: 2, rowIndex: 0, text: "A match", startSeconds: null, score: 1 }];
  await act(async () => searches[1].resolve(hit("Current meeting")));
  await act(async () => searches[0].resolve(hit("Old meeting")));
  assert.match(host.textContent, /Word result/);
  assert.match(host.textContent, /Current meeting/);
  assert.doesNotMatch(host.textContent, /Old meeting/);
  await type("third");
  await act(async () => fire());
  await act(async () => input.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  assert.deepEqual(cancelled, [searches[0].requestId, searches[2].requestId]);
  await act(async () => searches[2].resolve([]));
  assert.equal(input.getAttribute("aria-expanded"), "false");
});

test("paste recovery keeps both warnings with the right transcript and copies only speech", async t => {
  mockWindows("main");
  const queue = [
    [1, "first", "The microphone stopped before this dictation was finished. Check for a partial insertion before copying."],
    [2, "second", "Only the first 30 minutes were kept. The clipboard was busy."],
  ];
  mockIPC((cmd, args) => {
    if (cmd !== "dictation_pending_paste") return null;
    if (args.dismiss === queue[0]?.[0]) queue.shift();
    return queue[0] ?? null;
  }, { shouldMockEvents: true });
  const copied = [];
  const previous = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: {
    writeText: async text => { copied.push(text); },
  } });
  t.after(() => {
    if (previous) Object.defineProperty(navigator, "clipboard", previous);
    else delete navigator.clipboard;
  });
  const { PendingPaste } = await vite.ssrLoadModule("/src/components/PendingPaste.tsx");
  await mount(PendingPaste);
  const click = name => act(async () => [...host.querySelectorAll("button")].find(b => b.textContent === name).click());
  assert.match(host.textContent, /microphone stopped.*partial insertion/);
  await click("Copy transcript");
  await click("Dismiss");
  await act(async () => window.dispatchEvent(new Event("focus")));
  assert.doesNotMatch(host.textContent, /microphone stopped/);
  assert.match(host.textContent, /first 30 minutes.*clipboard was busy/);
  await click("Copy transcript");
  assert.deepEqual(copied, ["first", "second"]);
});

test("a recording that could not be transcribed can be tried again until its text is there", async () => {
  mockWindows("main");
  let kept = [4, 125_000], text = null, answer = () => { throw "The speech service could not transcribe this."; };
  const calls = [];
  mockIPC((cmd, args) => {
    if (cmd === "dictation_kept_recording") return kept;
    if (cmd === "dictation_pending_paste") return text;
    if (cmd === "dictation_retry") { calls.push(args); return answer(); }
    return null;
  }, { shouldMockEvents: true });
  const { PendingPaste } = await vite.ssrLoadModule("/src/components/PendingPaste.tsx");
  await mount(PendingPaste);
  const button = (name) => [...host.querySelectorAll("button")].find(b => b.textContent === name);
  assert.match(host.textContent, /Couldn't transcribe your dictation/);
  assert.match(host.textContent, /2 min/);

  await act(async () => button("Try again").click());
  assert.deepEqual(calls, [{ id: 4 }]);
  assert.match(host.querySelector('[role="alert"]').textContent, /could not transcribe this/);

  answer = () => false;
  await act(async () => button("Try again").click());
  assert.match(host.querySelector('[role="alert"]').textContent, /No words were heard/);
  assert.ok(button("Discard recording"), "nothing heard keeps the recording");

  answer = () => { kept = null; text = [4, "what was said", "The microphone stopped before this dictation was finished."]; return true; };
  await act(async () => button("Try again").click());
  assert.doesNotMatch(host.textContent, /Couldn't transcribe/);
  assert.match(host.textContent, /what was said/);
  assert.match(host.querySelector('[role="alert"]').textContent, /microphone stopped/);
  assert.ok(button("Copy transcript"));
});

test("discarding a kept recording names it and shows the next one", async () => {
  mockWindows("main");
  const queue = [[4, 60_000], [7, 180_000]], discarded = [];
  mockIPC((cmd, args) => {
    if (cmd !== "dictation_kept_recording") return null;
    if (args.discard !== null) { discarded.push(args.discard); queue.shift(); }
    return queue[0] ?? null;
  }, { shouldMockEvents: true });
  const { PendingPaste } = await vite.ssrLoadModule("/src/components/PendingPaste.tsx");
  await mount(PendingPaste);
  const discard = () => [...host.querySelectorAll("button")].find(b => b.textContent === "Discard recording");
  await act(async () => discard().click());
  assert.match(host.textContent, /3 min/);
  await act(async () => discard().click());
  assert.deepEqual(discarded, [4, 7]);
  assert.equal(discard(), undefined);
});

test("Meetings says that the microphone was lost while the captions still run", async t => {
  const update = await runningMeeting(t);
  const { Meetings } = await vite.ssrLoadModule("/src/views/Meetings.tsx");
  await mount(Meetings, { onGoTo: () => {}, onOpenNote: () => {}, onReviewSummary: () => {} });
  assert.ok(host.querySelector(".meeting-live"), "the live meeting is shown");
  assert.equal(host.querySelector(".live-caveats"), null);
  await update({ lostSources: { microphone: 58, systemAudio: null } });
  assert.match(host.querySelector(".live-caveats")?.textContent ?? "", /The microphone stopped\. What you say isn’t being recorded\./);
  await update({ lostSources: { microphone: null, systemAudio: null } });
  assert.equal(host.querySelector(".live-caveats"), null);
});

test("Meetings says that the audio isn't being saved, and never beside \"Recording continues\"", async t => {
  const update = await runningMeeting(t);
  const { Meetings } = await vite.ssrLoadModule("/src/views/Meetings.tsx");
  await mount(Meetings, { onGoTo: () => {}, onOpenNote: () => {}, onReviewSummary: () => {} });
  assert.ok(host.querySelector(".meeting-live"), "the live meeting is shown");
  const file = { failing: null, unwrittenSeconds: 0, minutesLeft: null };
  await update({ recordingFile: { ...file, minutesLeft: 12 } });
  assert.match(host.querySelector(".live-caveats")?.textContent ?? "", /room for about 12 more minutes/);

  await update({ recordingFile: file, state: "recording-without-transcript", transcriptFailure: "The transcriber stopped accepting audio." });
  assert.match(host.textContent, /Recording continues/);

  await update({ recordingFile: { ...file, failing: "disk-full", unwrittenSeconds: 3, minutesLeft: 0 }, lostSources: { microphone: null, systemAudio: 40 } });
  assert.match(host.querySelector(".live-caveats").textContent, /3 seconds lost.*less than a minute/);
  assert.match(host.querySelector(".live-caveats").textContent, /The disk is full, so the audio isn’t being saved\. Free some space/);
  assert.match(host.querySelector(".notice").textContent, /Not saving/);
  assert.equal(host.querySelector(".tile-label").textContent, "not saving");
  assert.equal(host.querySelector(".live-stage").textContent, "not saving");
  assert.match(host.querySelector(".live-caveats").textContent, /isn’t being saved.*sound output isn’t being recorded/);
  // Nothing may say that something is still kept.
  assert.doesNotMatch(host.textContent, /Recording continues|still being recorded|keep the available captions/);

  await update({ recordingFile: { ...file, unwrittenSeconds: 3 }, lostSources: { microphone: null, systemAudio: null } });
  assert.match(host.querySelector(".live-caveats").textContent, /About 3 seconds of audio are missing/);
  assert.match(host.textContent, /Recording continues/);
  assert.doesNotMatch(host.textContent, /isn’t being saved|not saving/i);

  // A loss that goes on now comes before room that is running out.
  await update({ recordingFile: { ...file, minutesLeft: 45 }, lostSources: { microphone: 58, systemAudio: null } });
  assert.match(host.querySelector(".live-caveats").textContent, /The microphone stopped.*The disk has room/);
});

test("the meeting window says that the audio isn't being saved", async t => {
  const file = { failing: "disk-full", unwrittenSeconds: 0, minutesLeft: null };
  const update = await runningMeeting(t, {
    state: "recording-without-transcript", recordingFile: file, lostSources: { microphone: null, systemAudio: 40 },
  });
  const { MeetingNotification } = await vite.ssrLoadModule("/src/MeetingNotification.tsx");
  await mount(MeetingNotification);
  const sign = () => host.querySelector("[data-recording-indicator]");
  assert.match(sign().textContent, /^Not saving 1:0/);
  assert.ok(sign().querySelector(".notify-alert"));
  const reason = () => sign().querySelector('[role="status"]').textContent;
  const initial = reason();
  assert.match(initial, /Disk full/);
  await update({ recordingFile: { ...file, unwrittenSeconds: 1, minutesLeft: 0 } });
  assert.match(sign().textContent, /1 second lost.*less than a minute/);
  assert.equal(reason(), initial);
  await update({ recordingFile: { ...file, unwrittenSeconds: 2, minutesLeft: 45 } });
  assert.match(sign().textContent, /2 seconds lost.*45 minutes/);
  assert.equal(reason(), initial);
  await update({ recordingFile: { ...file, failing: "other", unwrittenSeconds: 3, minutesLeft: 1 } });
  assert.match(reason(), /Disk write failed/);
  assert.match(sign().textContent, /3 seconds lost.*1 minute\./);
  await update({ recordingFile: { ...file, failing: null, unwrittenSeconds: 3 }, lostSources: { microphone: null, systemAudio: null } });
  assert.match(sign().textContent, /^Recording 1:0/);
  assert.match(sign().textContent, /About 3 seconds of audio are missing/);
  // Read aloud when it changes, without the clock that changes every second.
  assert.match(sign().querySelector('[role="status"]').textContent, /^Saving again, without captions\./);
  // So it doesn't count down the minutes from an hour.
  await update({ recordingFile: { ...file, failing: null, unwrittenSeconds: 3, minutesLeft: 45 } });
  assert.doesNotMatch(sign().textContent, /room for/);
  await update({ recordingFile: { ...file, failing: null, unwrittenSeconds: 3, minutesLeft: 9 } });
  assert.match(sign().textContent, /About 3 seconds lost\. The disk has room for about 9 minutes\./);
});

test("a new meeting offer doesn't show why an earlier recording couldn't start", async t => {
  const { installDevFixtures } = await vite.ssrLoadModule("/src/lib/devFixtures.ts");
  const { MeetingNotification } = await vite.ssrLoadModule("/src/MeetingNotification.tsx");
  t.mock.method(console, "info", () => {});
  installDevFixtures();
  t.after(() => {
    document.querySelector("[data-dev-fixtures]")?.remove();
    delete globalThis.kw;
  });
  const bridge = window.__TAURI_INTERNALS__;
  const answer = bridge.invoke;
  bridge.invoke = async (command, ...args) => {
    if (command === "meeting_accept_offer") throw "The disk has room for less than 5 minutes of recording.";
    return answer(command, ...args);
  };
  await mount(MeetingNotification);
  await act(async () => { globalThis.kw.offer("Zoom"); });
  await act(async () => host.querySelector(".notify-record").click());
  assert.match(host.querySelector('[role="alert"]').textContent, /less than 5 minutes/);
  await act(async () => { globalThis.kw.clearOffer(); });
  await act(async () => { globalThis.kw.offer("Zoom"); });
  assert.match(host.textContent, /it only runs during a call/);
  assert.doesNotMatch(host.textContent, /less than 5 minutes/);
});

test("room for a while longer doesn't hide in the meeting window that the captions ended", async t => {
  const room = minutesLeft => ({ failing: null, unwrittenSeconds: 0, minutesLeft });
  const update = await runningMeeting(t, {
    state: "recording-without-transcript", captionInterruption: "send-timeout", recordingFile: room(45),
  });
  const { MeetingNotification } = await vite.ssrLoadModule("/src/MeetingNotification.tsx");
  await mount(MeetingNotification);
  const sign = () => host.querySelector("[data-recording-indicator]");
  assert.match(sign().textContent, /Captions stopped\. The transcriber didn’t respond\./);
  await update({ recordingFile: room(9) });
  assert.match(sign().textContent, /room for about 9 more minutes/);
});

test("Diagnostics says why the folder for models can't be used, and shows no path in its place", async t => {
  const { installDevFixtures } = await vite.ssrLoadModule("/src/lib/devFixtures.ts");
  const { DiagnosticsView } = await vite.ssrLoadModule("/src/views/Diagnostics.tsx");
  t.mock.method(console, "info", () => {});
  installDevFixtures();
  t.after(() => {
    document.querySelector("[data-dev-fixtures]")?.remove();
    delete globalThis.kw;
  });
  const bridge = window.__TAURI_INTERNALS__;
  const answer = bridge.invoke;
  const diagnostics = await answer("diagnostics");
  const folder = diagnostics.modelCache.path;
  const row = () => [...host.querySelectorAll(".row")].find(r => r.textContent.startsWith("Model cache"));
  await mount(DiagnosticsView, { diagnostics });
  assert.ok(row().textContent.includes(folder));
  await act(async () => root.unmount());

  const broken = { ...diagnostics, modelCache: { path: "", fellBack: true, problem: "Ask this computer's administrator." } };
  bridge.invoke = (command, ...args) => command === "diagnostics" ? Promise.resolve(broken) : answer(command, ...args);
  await mount(DiagnosticsView, { diagnostics: broken });
  assert.match(row().textContent, /Unavailable.*local models can't be installed or used.*Ask this computer's administrator\./);
  assert.doesNotMatch(row().textContent, /letter such as/);
});

/** The import page over the fixtures, and the calls that choose and let go of files. */
async function mountImport(t) {
  const { installDevFixtures } = await vite.ssrLoadModule("/src/lib/devFixtures.ts");
  const { NotesUpload } = await vite.ssrLoadModule("/src/views/NotesUpload.tsx");
  t.mock.method(console, "info", () => {});
  installDevFixtures();
  t.after(() => {
    document.querySelector("[data-dev-fixtures]")?.remove();
    delete globalThis.kw;
  });
  const bridge = window.__TAURI_INTERNALS__;
  const answer = bridge.invoke;
  const calls = [];
  bridge.invoke = (command, ...args) => {
    if (/^(pick|release)_import_file/.test(command)) calls.push(command);
    return answer(command, ...args);
  };
  await mount(NotesUpload, { onOpenNote: () => {}, retryOf: null, onActivity: () => {} });
  const button = label => [...host.querySelectorAll("button")].find(b => b.textContent.trim().startsWith(label));
  return { bridge, calls, button };
}

test("a file chosen for import is let go when the page closes", async t => {
  const { calls, button } = await mountImport(t);
  await act(async () => button("Choose an audio file").click());
  assert.match(host.textContent, /interview\.m4a/);
  assert.deepEqual(calls, ["pick_import_file"]);
  await act(async () => root.unmount());
  root = undefined;
  assert.deepEqual(calls, ["pick_import_file", "release_import_files"]);
});

test("a file chosen after the import page has closed is let go at once", async t => {
  const { bridge, calls, button } = await mountImport(t);
  const chosen = Promise.withResolvers();
  const recorded = bridge.invoke;
  bridge.invoke = (command, ...args) =>
    command === "pick_import_file" ? chosen.promise : recorded(command, ...args);
  await act(async () => button("Choose a video file").click());
  await act(async () => root.unmount());
  root = undefined;
  calls.length = 0;
  await act(async () => { chosen.resolve({ id: "late", path: "C:\\fixture.mp4" }); });
  assert.deepEqual(calls, ["release_import_files"]);
});

test("a database stays chosen when its import fails and not once it is imported", async t => {
  const { bridge, button } = await mountImport(t);
  const answer = bridge.invoke;
  let refuse = true;
  bridge.invoke = async (command, ...args) => {
    if (command === "import_openwhispr" && refuse) throw "the import stopped";
    return answer(command, ...args);
  };
  const run = () => [...host.querySelectorAll("button")].find(b => b.textContent.trim() === "Import");
  await act(async () => button("Choose transcriptions.db").click());
  await act(async () => run().click());
  assert.match(host.textContent, /the import stopped/);
  assert.equal(run().disabled, false);
  refuse = false;
  await act(async () => run().click());
  assert.match(host.textContent, /Per-table detail/);
  assert.equal(run().disabled, true);
});

test("closing the window forgets a chosen file, but not one that is being imported", async t => {
  const { emit } = await import("@tauri-apps/api/event");
  const { bridge, calls, button } = await mountImport(t);
  const closeWindow = () => act(async () => { await emit("tauri://close-requested"); });
  await act(async () => button("Choose an audio file").click());
  assert.match(host.textContent, /interview\.m4a/);
  await closeWindow();
  assert.doesNotMatch(host.textContent, /interview\.m4a/);
  assert.deepEqual(calls, ["pick_import_file", "release_import_files"]);

  const running = Promise.withResolvers();
  const recorded = bridge.invoke;
  bridge.invoke = (command, ...args) =>
    command === "media_import_audio" ? running.promise : recorded(command, ...args);
  await act(async () => button("Choose an audio file").click());
  await act(async () => button("Import and transcribe").click());
  calls.length = 0;
  await closeWindow();
  assert.deepEqual(calls, []);
  await act(async () => { running.reject("the conversion failed"); });
  assert.match(host.textContent, /the conversion failed/);
  assert.equal(button("Import and transcribe").disabled, false, "the same file can be tried again");
});

for (const active of ["media", "database"]) {
  test(`closing during a ${active} import releases only the other selection`, async t => {
    const { emit } = await import("@tauri-apps/api/event");
    const { bridge, button } = await mountImport(t);
    const answer = bridge.invoke;
    const running = Promise.withResolvers();
    const media = active === "media";
    const released = [];
    bridge.invoke = (command, args, ...rest) => {
      if (command === "pick_import_file") return Promise.resolve(args.kind === "open-whispr-database"
        ? { id: "db", path: "C:\\fixture\\second.db" } : { id: "audio", path: "C:\\fixture\\interview.m4a" });
      if (command === (media ? "media_import_audio" : "import_openwhispr")) return running.promise;
      if (command === "release_import_files") released.push(args?.selectionId);
      return answer(command, args, ...rest);
    };
    const run = () => media ? button("Import and transcribe")
      : [...host.querySelectorAll("button")].find(b => b.textContent.trim() === "Import");
    await act(async () => button("Choose an audio file").click());
    await act(async () => button("Choose transcriptions.db").click());
    await act(async () => run().click());
    await act(async () => { await emit("tauri://close-requested"); });
    assert.doesNotMatch(host.textContent, media ? /second\.db/ : /interview\.m4a/);
    assert.deepEqual(released, [media ? "db" : "audio"]);
    await act(async () => { running.reject("try again"); });
    assert.match(host.textContent, media ? /interview\.m4a/ : /second\.db/);
    assert.equal(run().disabled, false);
  });
}

test("closing the window releases a late pick without dropping an active retry", async t => {
  const { emit } = await import("@tauri-apps/api/event");
  const { bridge, button } = await mountImport(t);
  const answer = bridge.invoke;
  const [chosen, running] = [Promise.withResolvers(), Promise.withResolvers()];
  const released = [];
  bridge.invoke = (command, args, ...rest) => {
    if (command === "pick_import_file" && args.kind === "open-whispr-database") return chosen.promise;
    if (command === "media_import_audio") return running.promise;
    if (command === "release_import_files") released.push(args?.selectionId);
    return answer(command, args, ...rest);
  };
  await act(async () => button("Choose an audio file").click());
  await act(async () => button("Import and transcribe").click());
  await act(async () => button("Choose transcriptions.db").click());
  await act(async () => { await emit("tauri://close-requested"); });
  await act(async () => { chosen.resolve({ id: "late", path: "C:\\fixture\\late.db" }); });
  assert.deepEqual(released, ["late"]);
  assert.doesNotMatch(host.textContent, /late\.db/);
  await act(async () => { running.reject("try again"); });
  assert.equal(button("Import and transcribe").disabled, false);
});

test("a file chosen while another is imported is still chosen when that one is done", async t => {
  const { bridge, button } = await mountImport(t);
  const answer = bridge.invoke;
  const [chosen, running] = [Promise.withResolvers(), Promise.withResolvers()];
  await act(async () => button("Choose an audio file").click());
  bridge.invoke = (command, ...args) => command === "pick_import_file" ? chosen.promise
    : command === "media_import_audio" ? running.promise : answer(command, ...args);
  // The dialog is open when the import of the first file starts.
  await act(async () => button("Choose a video file").click());
  await act(async () => button("Import and transcribe").click());
  await act(async () => { chosen.resolve({ id: "second", path: "C:\\fixture\\second.mp4" }); });
  await act(async () => { running.resolve({ noteId: 1 }); });
  assert.match(host.textContent, /second\.mp4/);
  assert.equal(button("Import and transcribe").disabled, false);
});

test("a new Find query goes to the next match from the page being read, and turning to it starts nothing over", async t => {
  const { useTranscriptFind } = await vite.ssrLoadModule("/src/lib/useTranscriptFind.ts");
  const { transcriptWindows } = await vite.ssrLoadModule("/src/lib/transcriptWindows.ts");
  // 600 lines drawn 128 at a time, with "möte" in every seventh.
  const rows = Array.from({ length: 600 }, (_, index) => ({ index, text: index % 7 === 0 ? "möte" : "annat", words: [] }));
  const pages = transcriptWindows(rows);
  // jsdom lays nothing out, so this stands in for it: the scroller's top is at 0, and of the drawn
  // page's 20px lines `top` is the first below it. A line on another page has no element, as in the panel.
  globalThis.getComputedStyle = () => ({ overflowY: "auto" });
  t.after(() => { delete globalThis.getComputedStyle; });
  const scroller = { parentElement: null, clientTop: 0, clientHeight: 400, classList: { contains: () => true },
    getBoundingClientRect: () => ({ top: 0 }) };
  const asideRef = { current: { parentElement: scroller, querySelector: () => null } };
  const reading = (page, top) => {
    const drawn = new Map();
    for (let row = page.first; row <= page.last; row += 1) {
      drawn.set(row, { getClientRects: () => [{}], getBoundingClientRect: () => ({ bottom: (row - top + 1) * 20 }) });
    }
    return { page, rowRefs: { current: drawn } };
  };
  let find, shown;
  const options = { rows, visible: false, playing: false, follow: false, onReleaseFollow: () => {}, asideRef,
    reveal: row => { shown.push(row); } };
  function Probe(props) { find = useTranscriptFind({ ...options, ...props }); return null; }
  for (const [at, top, expected] of [[0, 0, 0], [0, 100, 105], [1, 128, 133], [1, 255, 259], [4, 590, 595], [4, 599, 0]]) {
    shown = [];
    await mount(Probe, reading(pages[at], top));
    await act(async () => find.open());
    await act(async () => find.setQuery("möte"));
    assert.deepEqual(shown, [expected], `from line ${top}`);
    // The panel then draws the page the match is on.
    await act(async () => root.render(h(Probe, reading(pages.find(page => expected <= page.last), expected))));
    assert.deepEqual(shown, [expected], `once line ${expected} is drawn`);
    assert.equal(find.currentRow, expected);
    await act(async () => root.unmount());
    root = undefined;
  }
});

async function openTranscriptFind(t) {
  const { TranscriptPanel } = await vite.ssrLoadModule("/src/components/TranscriptPanel.tsx");
  const { transcriptSections, NO_SELECTION } = await vite.ssrLoadModule("/src/lib/transcriptLayout.ts");
  globalThis.getComputedStyle = window.getComputedStyle.bind(window);
  t.after(() => { delete globalThis.getComputedStyle; });
  const lines = { 3: "first middle", 10: "needle amber", 389: "middle", 529: "amber", 590: "needle amber" };
  const rows = Array.from({ length: 600 }, (_, index) => ({
    index, text: lines[index] ?? "other", startSeconds: index, endSeconds: index + 1,
    speaker: null, speakerId: null, words: [],
  }));
  await mount(TranscriptPanel, {
    rows, sections: transcriptSections(rows), recording: null, playing: false, visible: true,
    follow: false, selection: NO_SELECTION, suggestions: [], currentIndex: null, onReleaseFollow: () => {},
  });
  const click = label => act(async () => host.querySelector(`button[aria-label="${label}"]`).click());
  await click("Find in transcript");
  const input = host.querySelector(".transcript-find-input");
  const type = text => {
    Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value").set.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const page = () => host.querySelector(".transcript-pages span").textContent;
  const count = () => host.querySelector(".transcript-find-count")?.textContent;
  return { click, input, type, search: text => act(async () => type(text)), page, count };
}

test("Find ignores Enter and Shift+Enter while the new query is still deferred", async t => {
  const { flushSync } = await import("react-dom");
  const { click, input, type, search, page, count } = await openTranscriptFind(t);
  const buttons = () => ["Previous match", "Next match"].map(label =>
    host.querySelector(`button[aria-label="${label}"]`).disabled);
  const replaceAndStep = async (text, shiftKey) => {
    let disabled;
    await act(async () => {
      // Commit the typed value but leave React's deferred search pending.
      flushSync(() => type(text));
      assert.equal(input.value, text);
      disabled = buttons();
      input.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Enter", shiftKey, bubbles: true }));
    });
    assert.equal(count(), "2/2", "the old search must not take over the starting line");
    assert.deepEqual(disabled, [true, true]);
    assert.deepEqual(buttons(), [false, false]);
  };
  await search("first");
  for (let turn = 0; turn < 4; turn++) await click("Next transcript page");
  await replaceAndStep("needle", false);
  assert.equal(page(), "Lines 513–600 of 600");
  await click("Previous transcript page");
  await replaceAndStep("middle", true);
  assert.equal(page(), "Lines 385–512 of 600");
});

test("Find starts at the page the reader chose and keeps automatic jumps and refinements", async t => {
  const { click, search, page, count } = await openTranscriptFind(t);
  await search("first");
  assert.equal(count(), "1/1");
  for (let turn = 0; turn < 4; turn++) await click("Next transcript page");
  assert.equal(page(), "Lines 513–600 of 600");
  await search("needle");
  assert.equal(count(), "2/2");
  assert.equal(page(), "Lines 513–600 of 600");
  await click("Previous transcript page");
  assert.equal(count(), "0/2");
  await click("Next match");
  assert.equal(page(), "Lines 513–600 of 600");
  assert.equal(count(), "2/2");
  await click("Next match");
  assert.equal(page(), "Lines 1–128 of 600");
  await click("Previous match");
  assert.equal(page(), "Lines 513–600 of 600");
  await search("needle a");
  assert.equal(count(), "2/2");
  await search("");
  await search("amber");
  assert.equal(count(), "2/3", "clearing starts at line 513 again");
  await click("Previous transcript page");
  await search("middle");
  assert.equal(page(), "Lines 385–512 of 600");
  assert.equal(host.querySelector(".transcript-match-current")?.textContent, "middle");
});

test("the transcript rereads a speaker move after a lost reply and only retries the read after a failed refresh", async () => {
  const { useNoteTranscript } = await vite.ssrLoadModule("/src/components/note/useNoteTranscript.ts");
  let api, speaker = "First", writes = 0, failRead = false;
  mockIPC(async (command, args) => {
    if (command === "note_transcript_rows") {
      if (failRead) throw Error("Read interrupted");
      return {
        rows: [{ index: 0, text: "Hello", speaker: 0, startSeconds: 0, endSeconds: 1, words: [], moved: speaker !== "First" }],
        speakers: [{ id: speaker, name: speaker }],
        continuation: null,
      };
    }
    if (command === "note_speaker_suggestions") return [];
    if (command === "note_lines_set_speaker") {
      assert.deepEqual(args.lines, [{ index: 0, speakerId: speaker, text: "Hello" }]);
      writes += 1;
      speaker = args.target.name;
      if (writes === 1) throw { code: "unknown-commit", message: "Reply lost", unchanged: false };
      failRead = true;
    }
    return null;
  }, { shouldMockEvents: true });
  function Probe() {
    api = useNoteTranscript(101, async () => {}, { current: null });
    return null;
  }
  await mount(Probe);
  const move = name => api.moveLines(api.transcript.rows, { kind: "new", name });
  await act(async () => { await assert.rejects(move("Second"), /Reply lost/); });
  assert.equal(api.transcript.rows[0].speaker, "Second");
  await act(async () => { await move("Third"); });
  assert.equal(api.transcriptError, "Read interrupted");
  failRead = false;
  await act(async () => { await api.loadTranscript(); });
  assert.equal(api.transcript.rows[0].speaker, "Third");
  assert.equal(writes, 2);
});
