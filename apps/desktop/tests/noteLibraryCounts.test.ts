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
