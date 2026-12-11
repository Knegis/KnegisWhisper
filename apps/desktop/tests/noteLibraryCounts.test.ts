import { test } from "node:test";
import assert from "node:assert/strict";
import { groupCount, groupNotesByFolder, groupsToComplete, mergeNoteLists } from "../src/lib/noteGroups.js";
import type { Folder, NoteCounts } from "../src/generated/ipc-types.js";

const folder = (id: number): Folder => ({ id, name: `F${id}`, isDefault: false, sortOrder: id });
const note = (id: number, folderId: number | null, updatedAt: string) => ({ id, folderId, updatedAt });

test("a folder whose notes are all older than the newest loaded is counted, and read (KNEG-601)", () => {
  const loaded = [note(1, null, "2026-12-10"), note(2, 7, "2026-12-09")];
  const groups = groupNotesByFolder(loaded, [folder(7), folder(8)]);
  const counts: NoteCounts = { total: 5, unfiled: 1, folders: [{ folderId: 7, count: 1 }, { folderId: 8, count: 3 }] };
  assert.equal(groupCount(counts, 8, 0), 3, "not 0, as the loaded list said");
  assert.equal(groupCount(counts, 7, 1), 1);
  assert.equal(groupCount(counts, null, 1), 1);
  assert.deepEqual(groupsToComplete(groups, counts, new Set()), [8]);
  assert.deepEqual(groupsToComplete(groups, counts, new Set([8])), [], "a closed folder waits until it is opened");
});

test("the notes in no folder are read when the library holds more of them than it loaded", () => {
  const groups = groupNotesByFolder([note(1, null, "2026-12-10")], []);
  const counts: NoteCounts = { total: 4, unfiled: 4, folders: [] };
  assert.deepEqual(groupsToComplete(groups, counts, new Set()), [null]);
});

test("without counts nothing is read, and the loaded length stands", () => {
  const groups = groupNotesByFolder([note(1, 7, "2026-12-10")], [folder(7)]);
  assert.deepEqual(groupsToComplete(groups, null, new Set()), []);
  assert.equal(groupCount(null, 7, 1), 1);
});

test("two reads merge into one list, each note once, newest first", () => {
  const merged = mergeNoteLists(
    [note(3, 7, "2026-12-10"), note(1, null, "2026-12-08")],
    [note(2, 7, "2026-12-09"), note(3, 7, "2026-12-01")],
  );
  assert.deepEqual(merged.map((n) => [n.id, n.updatedAt]), [[3, "2026-12-10"], [2, "2026-12-09"], [1, "2026-12-08"]]);
});

test("a save reaches the per-group reads, so a cached read can't bring an old title back", async () => {
  const { acknowledgeInGroups } = await import("../src/lib/noteList.js");
  const item = (id: number, title: string, updatedAt: string, folderId: number | null = 8) => ({
    id, title, noteType: "personal", folderId, participants: null, audioDurationSeconds: null,
    createdAt: "2026-01-01", updatedAt, trashedAt: null, hasTranscript: false,
  });
  const lists = new Map<number | null, ReturnType<typeof item>[]>([
    [8, [item(5, "Old title", "2026-01-02"), item(4, "Other", "2026-01-01")]],
    [null, [item(9, "Loose", "2026-01-03", null)]],
  ]);
  const saved = item(5, "New title", "2026-12-11");
  const next = acknowledgeInGroups(lists, saved, 5, 500);
  assert.deepEqual(next.get(8)!.map((n) => n.title), ["New title", "Other"]);
  assert.deepEqual(next.get(null)!.map((n) => n.title), ["Loose"]);
  const gone = acknowledgeInGroups(lists, null, 5, 500);
  assert.deepEqual(gone.get(8)!.map((n) => n.id), [4], "a note no longer there leaves the read");
});

test("a saved note joins its own folder's cached read, so it stays listed once it leaves the newest hundred", async () => {
  const { acknowledgeInGroups } = await import("../src/lib/noteList.js");
  const item = (id: number, title: string, updatedAt: string, folderId: number | null) => ({
    id, title, noteType: "personal", folderId, participants: null, audioDurationSeconds: null,
    createdAt: "2026-01-01", updatedAt, trashedAt: null, hasTranscript: false,
  });
  // Opened from search: not among the folder's cached 500.
  const lists = new Map<number | null, ReturnType<typeof item>[]>([
    [8, [item(4, "Cached", "2026-01-01", 8)]],
    [9, [item(6, "Elsewhere", "2026-01-01", 9)]],
  ]);
  const next = acknowledgeInGroups(lists, item(5, "Saved now", "2026-12-11", 8), 5, 500);
  assert.deepEqual(next.get(8)!.map((n) => n.id), [5, 4]);
  assert.deepEqual(next.get(9)!.map((n) => n.id), [6]);
  assert.equal(next.get(9), lists.get(9), "a list the save doesn't touch is kept, not copied");
});
