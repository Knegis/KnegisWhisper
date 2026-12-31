import assert from "node:assert/strict";
import { test } from "node:test";
import { commands, checkWrappers } from "./generate.mjs";

const registry = "tauri::generate_handler![notes::save, activity,]";
const save = [
  "#[tauri::command]",
  "pub(crate) async fn save(window: tauri::WebviewWindow, state: State<'_, Arc<Db>>,",
  "note_id: i64, old_name: Option<String>, flags: Vec<bool>, /* ignored */)",
  "-> Result<Option<crate::Note>, WriteError> { todo!() }",
].join("\n");
const activity = "#[tauri::command] fn activity(app: tauri::AppHandle) {}";

test("covers injected arguments, camelCase, nested types and no payload", () => {
  assert.deepEqual(commands(registry, [save, activity]), [
    { name: "activity", fields: [], response: "void" },
    { name: "save", fields: ["noteId: number", "oldName?: string | null", "flags: Array<boolean>"], response: "Wire.Note | null" },
  ]);
});

test("commented or string declarations cannot hide a missing command", () => {
  for (const hidden of ["// " + activity, "/* " + activity + " */", 'let text = r#"' + activity + '"#;']) {
    assert.throws(() => commands(registry, [save, hidden]), /Missing command declaration for activity/);
  }
  assert.throws(() => commands("// " + registry, [save, activity]), /Missing registered/);
});

test("rejects ambiguous registrations and unsupported wire formats", () => {
  assert.throws(() => commands("generate_handler![a, b::a]", []), /Duplicate/);
  assert.throws(() => commands(registry, [activity, save, save]), /Ambiguous/);
  assert.throws(() => commands(registry, [activity, save.replace("Vec<bool>", "Unknown<bool>")]), /Unknown generic/);
  assert.throws(() => commands(registry, [activity, save.replace("tauri::command", "tauri::command(rename_all = \"snake_case\")")]), /Missing command/);
});

// Such an error reaches the page as an object, which prints as "[object Object]".
test("a wrapper turns a structured error into one that can be read", () => {
  const declared = type => commands("generate_handler![activity]", ["#[tauri::command] fn activity(app: tauri::AppHandle) -> " + type + " {}"]);
  const specs = declared("Result<(), crate::commands::ActionError>");
  // As rustfmt wraps a long one.
  assert.deepEqual(declared("Result<\n    (),\n    crate::commands::ActionError,\n>"), specs);
  checkWrappers(declared("Result<(), String>"), 'invoke("activity")');
  for (const call of ['invoke("activity").catch(actionFailure)', 'invoke("activity", { a: b(1) })\n    .catch(actionFailure)']) {
    checkWrappers(specs, call);
  }
  for (const call of ['invoke("activity")', 'invoke("activity").then(actionFailure)', 'invoke("activity"); other().catch(actionFailure)',
    'invoke("activity").catch(actionFailure); invoke("activity")']) {
    assert.throws(() => checkWrappers(specs, call), /activity.*actionFailure/, call);
  }
});

test("a comment, string or dynamic dispatch cannot satisfy command coverage", () => {
  const specs = commands(registry, [save, activity]);
  const start = "export const active = () => invoke('activity');\n";
  const call = 'invoke("save", { noteId: 7 })';
  checkWrappers(specs, start + "export const save = () => " + call);
  for (const text of ["// " + call, "/* " + call + " */", "'" + call + "'", "object." + call]) {
    assert.throws(() => checkWrappers(specs, start + text), /No renderer wrapper.*save/);
  }
  assert.throws(() => checkWrappers(specs, start + "invoke(which)"), /literal command/);
  assert.throws(() => checkWrappers(specs, start + call + "; invoke('gone')"), /Unknown command.*gone/);
});
