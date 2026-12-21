import assert from "node:assert/strict";
import test from "node:test";
import { readFile } from "node:fs/promises";
import { failureEvidence } from "./native-windows.mjs";
import { compare, describe, matchBaseline, metrics, observation } from "./performance.mjs";

function run() {
  const values = [99,100,101,99,102,100,98,100,101,99,103];
  return {version:1,complete:true,requested:values.length,revision:"1".repeat(40),
    environment:{ runner:"example",cpu:"Fixture",speech:true,model:"Base" },
    samples:values.map(n => ({
      launchUs:n*5000, desktopPeakBytes:n*600000, stopUs:n*50,
      searchUs:n*10, searchP90Us:n*20, firstDictationUs:n*50000,
      modelPeakBytes:n*2700000,modelLoadUs:n*20000,deliveryUs:n*30000,
    }))};
}

test("A deliberate slowdown fails the correct path, including cold launch and local recognition", () => {
  const previous = run();
  assert.equal(compare(previous,run()).status, "pass");
  for (const field of Object.keys(previous.samples[0])) {
    const current = run();
    for (const row of current.samples) row[field] *= 2;
    const result = compare(previous,current);
    assert.equal(result.status, "regression");
    assert.deepEqual(result.changes.filter(x=>x.regressed).map(x=>x.field),[field]);
  }
});

test("Limits follow observed variance and one outlier does not dominate the median", () => {
  const steady = describe([9,10,9,10,9,10,11,10,11,10,12]);
  assert.equal(steady.median,10);
  assert.equal(steady.mad,1);
  assert.equal(steady.limit,15);
  assert.ok(describe([5,12,10,4,8,7,17,20,19,15,10]).limit > steady.limit);
  const current = run();
  current.samples[0].stopUs *= 50;
  assert.equal(compare(run(),current).status, "pass");
});

test("A missing baseline and changed CPU, model, input or runner never give a pass", () => {
  const current = run();
  assert.equal(matchBaseline([],current).status,"unbaselined");
  for (const field of ["cpu","model","runner","audioSha256","webview","scenario"]) {
    const changed = run();
    changed.environment[field] = "changed";
    assert.equal(compare(changed,current).status,"unbaselined");
    assert.equal(matchBaseline([changed,current],current).status,"pass");
  }
  assert.throws(()=> matchBaseline([run(),run()],current), /Multiple/);
});

test("Refuse incomplete runs and recompute thresholds from actual observations", () => {
  const base = run();
  for (const edit of [{requested:10},{complete:false},{dirty:true},{sourceChanged:true},{revision:""},
    {samples:base.samples.slice(0,8),requested:8}]) {
    assert.throws(()=>compare({...base,...edit},run()), /complete clean/);
  }
  base.metrics = { launchUs:{limit:Infinity} };
  const slower = run();
  for (const row of slower.samples) row.launchUs *= 2;
  assert.equal(compare(base,slower).status,"regression");
  delete base.samples[0].launchUs;
  assert.throws(()=>compare(base,run()), /Bad samples/);
});

test("Consistent observations allow small between-run drift, but catch a real shift", () => {
  const steady = run();
  for (const row of steady.samples) row.stopUs = 10000;
  assert.equal(describe(steady.samples.map(row=>row.stopUs)).limit,10500);
  for (const [shift,status] of [[1,"pass"],[2,"pass"],[500,"pass"],[501,"regression"]]) {
    const current = run();
    for (const row of current.samples) row.stopUs = 10000 + shift;
    assert.equal(compare(steady,current).status,status);
  }
});

test("The reviewed local speech threshold table can be regenerated from raw observations", async () => {
  const file = new URL("./performance-baselines/local-ryzen-ai7-350-speech-1.json",import.meta.url);
  const local = JSON.parse(await readFile(file,"utf8"));
  assert.deepEqual(metrics(local),local.metrics);
  assert.equal(compare(local,local).status,"pass");
});

test("A relaunched test reports its child's failure, not only its own", () => {
  // The shape window_ipc_native_test printed on the hosted runner (KNEG-701).
  const child = "thread 'main' (4) panicked at apps\\desktop\\src-tauri\\src\\window_ipc_native_test.rs:210:14:\n"
    + 'called `Result::unwrap()` on an `Err` value: Os { code: 2, kind: NotFound, message: "private path" }\n';
  const stderr = "thread 'window_ipc' (3) panicked at apps\\desktop\\src-tauri\\src\\window_ipc_native_test.rs:110:13:\n"
    + "running 1 test\nprivate dictation " + "x".repeat(9000) + "\n" + child + child
    + "note: run with `RUST_BACKTRACE=1`\n";
  const evidence = failureEvidence({ok:false,code:101,stdout:"",stderr});
  assert.deepEqual(evidence, { reason:"panic",
    location:"apps/desktop/src-tauri/src/window_ipc_native_test.rs:110:13",
    panics:[
      {reason:"panic",location:"apps/desktop/src-tauri/src/window_ipc_native_test.rs:110:13"},
      {reason:"panic",location:"apps/desktop/src-tauri/src/window_ipc_native_test.rs:210:14",osError:2,kind:"NotFound"},
    ] });
  assert.doesNotMatch(JSON.stringify(evidence),/private/);
  const many = Array.from({length:20},(_,i)=>`panicked at crates/notes-core/src/a.rs:${i+1}:1:\nprivate\n`).join("");
  assert.equal(failureEvidence({ok:false,code:101,stdout:many,stderr:""}).panics.length,8);
});

test("First failure diagnostics use bounded metadata and omit private text", () => {
  const failed = { ok:false,code:101,ms:500,stdout:"private sentence",stderr:
    "thread panicked at C:\\Users\\private\\app\\apps\\desktop\\src-tauri\\src\\meeting\\test.rs:27:3:\nassertion failed: private note" };
  assert.deepEqual(failureEvidence(failed), {reason:"assertion",location:"apps/desktop/src-tauri/src/meeting/test.rs:27:3"});
  assert.throws(()=>observation(failed), error => {
    assert.equal(error.failure.exit,101);
    assert.equal(error.failure.ms,500);
    assert.doesNotMatch(JSON.stringify(error.failure),/private/);
    return true;
  });
  assert.equal(failureEvidence({...failed,timedOut:true}).reason,"timeout");
  assert.equal(failureEvidence({...failed,launchError:true}).reason,"launch");
  assert.equal(failureEvidence({...failed,code:0}).reason,"missing-test");
  const valid = {...failed,ok:true,code:0,stdout:'test example ... KW_BENCH {"stopUs":10}\n'};
  assert.deepEqual(observation(valid),{stopUs:10});
  for (const stdout of ["","KW_BENCH private",valid.stdout.repeat(2)]) {
    assert.throws(()=>observation({...valid,stdout}), error => error.failure.reason === "malformed-benchmark");
  }
});
