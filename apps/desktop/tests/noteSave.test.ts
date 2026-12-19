import assert from "node:assert/strict";
import test from "node:test";
import { NoteSaver, type NoteText } from "../src/lib/noteSave.js";
import { writeCode, writeFailure } from "../src/lib/writeError.js";

function fixture(strippedTitle = false) {
  const row: NoteText = { title: "Initial", content: strippedTitle ? "# Initial\n\n* one" : "* one" };
  const ops: string[] = [];
  let loss: "before" | "after" | null = null;
  let unreadable = false;
  const saver = new NoteSaver(row, {
    async read() {
      ops.push("read");
      if (unreadable) throw new Error("Offline");
      return { ...row };
    },
    async write(request) {
      ops.push("write");
      const drop = loss;
      loss = null;
      if (drop === "before") throw new Error("IPC lost");
      if ((request.title !== undefined && request.expectedTitle !== row.title) ||
          (request.content !== undefined && request.expectedContent !== row.content)) {
        writeFailure({ code: "conflict", message: "Annan version", recovery: "review", reference: "opaque" });
      }
      if (request.content !== undefined) row.content = request.content;
      if (request.title !== undefined) row.title = request.title;
      if (drop === "after") throw new Error("IPC lost");
      return true;
    },
  });
  saver.ready("- one", strippedTitle);
  return { saver, row, ops, lose: (when: typeof loss) => { loss = when; }, offline: (value: boolean) => { unreadable = value; } };
}

for (const stage of ["before", "after"] as const) {
  test(`an intercepted ${stage}-commit reply is read back before retry`, async () => {
    const { saver, row, ops, lose } = fixture();
    lose(stage);
    await assert.rejects(saver.save({ title: "Draft" }), /IPC/);
    await saver.save({ title: "Draft" });
    assert.equal(row.title, "Draft");
    assert.deepEqual(ops, stage === "after" ? ["write", "read"] : ["write", "read", "write"]);
  });
}

test("undo after a lost reply writes the exact original markdown after read-back", async () => {
  const { saver, row, ops, lose, offline } = fixture();
  lose("after");
  await assert.rejects(saver.save({ content: "B" }));
  offline(true);
  await assert.rejects(saver.save({ content: "- one" }));
  assert.ok(saver.needsReadBack());
  offline(false);
  await saver.save({ content: "- one" });
  assert.equal(row.content, "* one");
  assert.deepEqual(ops, ["write", "read", "read", "write"]);
});

test("a conflicting write needs explicit replacement and never rewrites another field", async () => {
  const { saver, row, ops } = fixture();
  row.title = "Renamed";
  row.content = "Other editor";
  await assert.rejects(saver.save({ title: "Draft", content: "- one" }), e => writeCode(e) === "conflict");
  await assert.rejects(saver.save({ title: "Draft 2" }), e => writeCode(e) === "conflict");
  assert.deepEqual(ops, ["write"]);
  await saver.save({ title: "Draft 2" }, true);
  assert.deepEqual(row, { title: "Draft 2", content: "Other editor" });
  assert.deepEqual(ops, ["write", "read", "write"]);
});

test("an intervening edit after an unconfirmed save is preserved", async () => {
  const { saver, row, lose } = fixture();
  lose("after");
  await assert.rejects(saver.save({ content: "B" }));
  row.content = "External";
  await assert.rejects(saver.save({ content: "C" }), e => writeCode(e) === "conflict");
  assert.equal(row.content, "External");
});

test("renaming a note preserves the exact stored Markdown after editor normalization", async () => {
  const { saver, row, ops } = fixture();
  const patch = await saver.save({ title: "Next", content: "- one" });
  assert.deepEqual(patch, { title: "Next" });
  assert.deepEqual(row, { title: "Next", content: "* one" });
  assert.deepEqual(ops, ["write"]);
});

test("a rename cannot remove a trailing blank line when the reopened editor collapses it", async () => {
  const row: NoteText = { title: "Before", content: "Body\n\n" };
  const writes: object[] = [];
  const saver = new NoteSaver(row, {
    async read() { return { ...row }; },
    async write(request) { writes.push(request); return true; },
  });
  saver.ready("Body\n");
  await saver.save({ title: "After", content: "Body\n" });
  assert.deepEqual(writes, [{ title: "After", expectedTitle: "Before" }]);
});

test("renaming a note cannot strip the original heading from an intervening external edit", async () => {
  const { saver, row } = fixture(true);
  row.content = "# Initial\n\nExternal";
  const patch = await saver.save({ title: "Next", content: "- one" });
  assert.deepEqual(patch, { title: "Next" });
  assert.deepEqual(row, { title: "Next", content: "# Initial\n\nExternal" });
});

test("renaming tidies the original heading once only when the body still matches", async () => {
  const { saver, row } = fixture(true);
  await saver.save({ title: "Next", content: "- one" });
  assert.equal(row.content, "- one");
  row.content = "External";
  await saver.save({ title: "New name", content: "- one" });
  assert.deepEqual(row, { title: "New name", content: "External" });
});

test("undo after editing and renaming a legacy body never resurrects its discarded title", async () => {
  const row: NoteText = { title: "Kickoff", content: "# Kickoff\n\nbody" };
  const saver = new NoteSaver(row, {
    async read() { return { ...row }; },
    async write({ title, content, expectedContent }) {
      if (title !== undefined) row.title = title;
      if (content !== undefined) {
        assert.equal(expectedContent, row.content);
        row.content = content;
      }
      return true;
    },
  });
  saver.ready("body", true);
  await saver.save({ content: "body!" });
  await saver.save({ title: "Launch", content: "body!" });
  await saver.save({ content: "body" });
  assert.deepEqual(row, { title: "Launch", content: "body" });
});

test("a replacement is authorized for one conflict only, even after a lost reply", async () => {
  const { saver, row, lose } = fixture();
  row.title = "Conflict";
  await assert.rejects(saver.save({ title: "Draft" }), e => writeCode(e) === "conflict");
  lose("after");
  await assert.rejects(saver.save({ title: "Draft" }, true));
  row.title = "Changed again";
  await assert.rejects(saver.save({ title: "Draft" }, true), e => writeCode(e) === "conflict");
  assert.equal(row.title, "Changed again");
});
