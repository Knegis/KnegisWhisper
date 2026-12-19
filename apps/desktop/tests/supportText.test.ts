import { strict as assert } from "node:assert";
import test from "node:test";
import { supportText } from "../src/lib/supportText.js";

const reference = "1b096210ef6e4cc89ce8a8e9dc3aa787";
const entry = { code: "KW-INS-02", reference, problem: "SENTINEL_TRANSCRIPT", action: "SENTINEL_CREDENTIAL" };
const input = {
  appVersion: "0.2.0", os: "windows", arch: "x86_64", recent: [entry],
  modelCache: { path: "SENTINEL_NOTE" }, logFile: "SENTINEL_AUDIO.wav",
  credentialStore: { reason: "SENTINEL_SECRET" },
  systemAudio: { device: "SENTINEL_PERSON" },
};

test("Support copy only includes platform, version, stable codes and generated references", () => {
  assert.equal(supportText(input), `KnegisWhisper 0.2.0 (windows x86_64)\nKW-INS-02 ${reference}`);
  const malformed = {
    ...input, os: "windows SENTINEL", arch: "SENTINEL", appVersion: "1.0.0-SENTINEL",
    recent: [{ ...entry, reference: "SENTINEL" }, { ...entry, code: "KW-INS-02\nSENTINEL" }],
  };
  assert.equal(supportText(malformed), "KnegisWhisper unknown (unknown unknown)");
});
