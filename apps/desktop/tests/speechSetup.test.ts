import { test } from "node:test";
import assert from "node:assert/strict";
import { downloadSize, localChoiceReady, recommendSpeech } from "../src/lib/speechSetup.js";
import { routeStep } from "../src/lib/setupGuide.js";

const device = { cpuThreads: 8, runtimeBytes: 8_361_840, remembered: null };
const local = { runningModel: null, models: [], serverInstalled: false };
const offline = { cliInstalled: true, selected: null, models: [] };
const cached = { ...local, models: [{ id: "kb-whisper-base", installed: true }] };

test("localized first installation uses pinned assets and precise sizes", () => {
  const sv = recommendSpeech(device, local, ["sv"]);
  assert.equal(sv?.id, "kb-whisper-base");
  assert.equal(sv?.total, 55_295_450 + 8_361_840);
  assert.equal(downloadSize(sv!.total), "63.7 MB");
  for (const languages of [[], ["sv", "en"], ["da"], ["en"]]) {
    const auto = recommendSpeech(device, cached, languages);
    assert.equal(auto?.id, "base");
    assert.equal(auto?.total, 147_951_465 + device.runtimeBytes);
  }
  assert.equal(recommendSpeech({ ...device, cpuThreads: 2 }, local, ["sv"])?.id, "kb-whisper-tiny");
  assert.equal(recommendSpeech({ ...device, cpuThreads: 2 }, local, [])?.id, "tiny");
  assert.equal(recommendSpeech({ ...device, runtimeBytes: null }, local, []), null);
  assert.equal(recommendSpeech(null, cached, ["sv"]), null);
});

test("interrupted installs offer only missing assets", () => {
  assert.equal(recommendSpeech(device, cached, ["sv"])?.total, device.runtimeBytes);
  assert.equal(recommendSpeech(device, { ...cached, serverInstalled: true }, ["sv"])?.total, 0);
  assert.equal(recommendSpeech(device, { ...local, serverInstalled: true }, ["sv"])?.total, 55_295_450);
});

test("local route readiness requires a usable engine and its selected or remembered model", () => {
  assert.equal(routeStep({ destination: "local", isLocal: true, problem: null }, [], false).done, false);
  assert.equal(localChoiceReady(cached, offline, "kb-whisper-base"), false);
  const ready = { ...cached, serverInstalled: true };
  assert.equal(localChoiceReady(ready, offline, null), false);
  assert.equal(localChoiceReady(ready, offline, "kb-whisper-base"), true);
  assert.equal(localChoiceReady(ready, { ...offline, selected: "other" }, "kb-whisper-base"), false);
  const other = { ...offline, selected: "other", models: [{ id: "other", installed: true, usedFor: "dictation" as const }] };
  assert.equal(localChoiceReady(local, other, null), true);
  assert.equal(localChoiceReady(local, { ...other, cliInstalled: false }, null), false);
});
