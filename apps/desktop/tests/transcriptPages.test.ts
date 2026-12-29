import assert from "node:assert/strict";
import test from "node:test";
import { readTranscriptPages } from "../src/lib/transcriptPages.js";
import type { TranscriptPage } from "../src/generated/ipc-types.js";
import { lineAt, rangeSelection } from "../src/lib/transcriptLayout.js";

const page = (index: number, continuation: string | null): TranscriptPage => ({
  rows: [{index, text: String(index), startSeconds:index, endSeconds:index+1, speaker:0, moved:false, words:[]}],
  speakers: [{id:"speaker_0",name:"Åsa"}],
  continuation,
});

test("page-local labels resolve without shifting deep links, playback or range selection", async () => {
  const requests: (string | null)[] = [];
  const rows = await readTranscriptPages(async token => {
    requests.push(token);
    return token === null ? page(0, "next") : page(1, null);
  });
  assert.deepEqual(requests,[null,"next"]);
  assert.equal(rows[1]?.speaker, "Åsa");
  assert.equal(rows[1]?.speakerId, "speaker_0");
  assert.equal(lineAt(rows,1.5)?.index,1);
  assert.deepEqual(rangeSelection(rows,0,1),[0,1]);
});

test("superseding an in-flight request stops it before another page is requested", async () => {
  let active=true;
  let calls=0;
  const rows = await readTranscriptPages(async () => { calls++; active=false; return page(0,"obsolete"); }, () => active);
  assert.deepEqual(rows,[]);
  assert.equal(calls,1);
});

test("skipped indices and absent dictionary entries reject the response", async () => {
  await assert.rejects(readTranscriptPages(async () => page(1,null)), /Invalid transcript row/);
  await assert.rejects(readTranscriptPages(async () => ({ ...page(0,null), speakers:[] })), /Invalid transcript row/);
});
