import test from "node:test";
import assert from "node:assert/strict";
import { lineTextParts, lineWordParts, transcriptWindows, visibleSections, windowForRow } from "../src/lib/transcriptWindows.js";
import { transcriptSections } from "../src/lib/transcriptLayout.js";
import type { TranscriptRow } from "../src/generated/ipc-types.js";

function row(index:number, text="Words"): TranscriptRow {
  return {index, text, speaker:"Speaker", speakerId:"speaker_0", moved:false, words:[], startSeconds:index, endSeconds:index+1};
}
test("row pages retain global indices, same-speaker turn identity and last-row navigation", () => {
  const rows=Array.from({length:300},(_,i)=>row(i));
  const pages=transcriptWindows(rows), sections=transcriptSections(rows);
  assert.deepEqual(pages,[{first:0,last:127},{first:128,last:255},{first:256,last:299}]);
  const subset=visibleSections(sections,pages[2]!);
  assert.equal(subset[0]!.turns[0]!.key,sections[0]!.turns[0]!.key);
  assert.equal(subset[0]!.turns[0]!.rows[0]!.index,256);
  assert.equal(windowForRow(pages,299),2);
  assert.equal(windowForRow(pages,300),-1);
  assert.deepEqual(pages.flatMap(page=>visibleSections(sections,page).flatMap(s=>s.turns.flatMap(t=>t.rows))),rows);
});
test("render windows limit wrapped text and timed words independently of row count",()=>{
  const text="x".repeat(10_000);
  const rows=Array.from({length:8},(_,i)=>row(i,text));
  assert.deepEqual(transcriptWindows(rows),[{first:0,last:2},{first:3,last:5},{first:6,last:7}]);
  const words=Array.from({length:400},()=>({text:"a",start:0,end:1}));
  assert.deepEqual(transcriptWindows([0,1].map(i=>({...row(i),words}))),[{first:0,last:0},{first:1,last:1}]);
});

test("long-row parts preserve Unicode text and map every word control to its original timing", () => {
  const text = "x".repeat(8191) + "😊" + "z".repeat(12000);
  const parts = lineTextParts(text);
  assert.ok(parts.every(([from,to]) => to-from <= 8192));
  assert.ok(parts.every(([from,to]) => Array.from(text.slice(from,to)).every(char => char.length === 2 || !/[\ud800-\udfff]/u.test(char))));
  assert.equal(parts.map(([from,to])=>text.slice(from,to)).join(""),text);
  const words = [{text},...Array.from({length:400},(_,i)=>({text:String(i)}))];
  const pages = lineWordParts(words);
  assert.ok(pages.every(page=>page.length<=128 && page.reduce((sum,piece)=>sum+piece.text.length,0)<=8192));
  for (const [index, word] of words.entries()) {
    assert.equal(pages.flat().filter(piece=>piece.word===index).map(piece=>piece.text).join(""),word.text);
  }
});
