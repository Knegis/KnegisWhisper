import assert from "node:assert/strict";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { ESLint } from "eslint";

const lint = new ESLint({ cwd: fileURLToPath(new URL("../", import.meta.url)) });
// Use an in-memory source path to exercise the exact tsx glob and parser.
async function rules(source) {
  const [report] = await lint.lintText(source, { filePath: "src/components/Example.tsx" });
  return report.messages.map(message => message.ruleId);
}
test("conditional hooks are rejected", async () => {
  assert.deepEqual(await rules("function Panel({open}: {open:boolean}) { if (open) useState(0); return null; }"),
    ["react-hooks/rules-of-hooks"]);
});
test("stale closures are rejected", async () => {
  assert.deepEqual(await rules("function Panel({id}: {id:number}) { useEffect(() => { show(id); }, []); return null; }"),
    ["react-hooks/exhaustive-deps"]);
});
test("an unconditional typed hook with the right dependency passes", async () => {
  assert.deepEqual(await rules("function Panel({id}: {id:number}) { useEffect(() => { show(id); }, [id]); return <span/>; }"), []);
});
