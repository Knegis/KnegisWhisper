// Windows comparison runs use a fresh process for every observation.
// Never merge retries or mark an unknown runner as a performance pass.
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { cpus, release, totalmem } from "node:os";
import { basename, dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { isDeepStrictEqual, parseArgs } from "node:util";
import { isEntryPoint } from "./entry.mjs";
import { attempt, childEnvironment, desktopTestBinary, digest, failureEvidence, runCase } from "./native-windows.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
const desktop = join(root, "apps/desktop");
const tests = {
  launch: "benchmark::cold_launch",
  stop: "meeting::runtime_harness::sustained::stop_benchmark",
  search: "commands::workflow_ipc_tests::search_benchmark",
  speech: "meeting::correction::tests::bench::first_dictation",
};
const git = (...args) => execFileSync("git", args, { cwd: root, encoding: "utf8" }).trim();
const read = async file => JSON.parse(await readFile(file, "utf8"));
const sorted = a => [...a].sort((a, b) => a - b);
function median(values) {
  const a = sorted(values);
  return (a[Math.floor((a.length - 1) / 2)] + a[Math.floor(a.length / 2)]) / 2;
}

export function describe(samples) {
  if (!samples.length || samples.some(v => !(v > 0) || !Number.isFinite(v))) throw Error("Bad samples");
  const middle = median(samples);
  const mad = median(samples.map(n => Math.abs(n - middle)));
  const p90 = sorted(samples)[Math.ceil(samples.length * 0.9) - 1];
  // Three robust standard deviations or the measured upper tail, whichever
  // is larger. The minimum allowance covers rounding and run-to-run
  // shifts for metrics with very little within-run variance.
  const limit = Math.ceil(Math.max(p90, middle + 3 * 1.4826 * mad, middle + 1, middle * 1.05));
  return { median: middle, mad, p90, limit };
}

export function metrics(report) {
  const fields = ["launchUs", "desktopPeakBytes", "stopUs", "searchUs", "searchP90Us"];
  if (report.environment.speech) fields.push("firstDictationUs","modelLoadUs","deliveryUs","modelPeakBytes");
  return Object.fromEntries(fields.map(key => [key,describe(report.samples.map(row => row[key]))]));
}

export function compare(previous, current) {
  for (const data of [previous, current]) {
    if (data.version !== 1 || data.samples.length < 9 || data.samples.length !== data.requested ||
        !data.complete || data.dirty || data.sourceChanged || !/^[0-9a-f]{40}$/.test(data.revision)) {
      throw Error("Comparison requires complete clean runs with at least nine samples");
    }
  }
  if (!isDeepStrictEqual(previous.environment, current.environment)) {
    return { status: "unbaselined", reason: "Different hardware, software or input" };
  }
  const base = metrics(previous);
  const now = metrics(current);
  const changes = Object.entries(base).map(([field, {median: old,limit}]) =>
    ({field, old, current: now[field].median, limit, regressed: now[field].median > limit}));
  return { status: changes.some(row => row.regressed) ? "regression" : "pass", changes };
}

export function matchBaseline(candidates, current) {
  const suitable = candidates.filter(base => isDeepStrictEqual(base.environment, current.environment));
  if (suitable.length > 1) throw Error("Multiple reviewed baselines for this environment");
  if (suitable.length === 0) return {status:"unbaselined", reason:"No comparable reviewed baseline"};
  const previous = suitable[0];
  return { ...compare(previous, current), baseline: previous.revision };
}

export function observation(result) {
  const messages = result.stdout.split(/\r?\n/).filter(line => line.includes("KW_BENCH "));
  if (result.ok && messages.length === 1) {
    try {
      const row = JSON.parse(messages[0].split("KW_BENCH ")[1]);
      if (row && typeof row === "object" && !Array.isArray(row)) return row;
    } catch { /* Fail with a controlled reason, without including invalid output. */ }
  }
  const failure = result.ok ? {reason:"malformed-benchmark"} : failureEvidence(result);
  throw Object.assign(Error("Benchmark observation failed"), {
    failure: { exit:result.code, ms:result.ms, ...failure },
  });
}

async function once(exe, id, out) {
  const env = childEnvironment();
  const temp = await mkdtemp(join(out,"sample-"));
  try {
    if (id === "launch") {
      env.KW_AUTOMATION_PROFILE = join(temp,"cold-launch");
      env.WEBVIEW2_USER_DATA_FOLDER = join(temp,"browser");
    }
    const result = await runCase(exe, tests[id], env, id === "speech" ? 180000 : 60000);
    return observation(result);
  } finally {
    if (dirname(resolve(temp)) !== resolve(out) || !basename(temp).startsWith("sample-")) {
      throw Error("Unexpected temporary profile");
    }
    await rm(temp, {recursive:true, force:true, maxRetries:10, retryDelay:200});
  }
}

async function measure(options) {
  if (process.platform !== "win32") throw Error("Requires Windows and WebView2");
  const requested = Number(options.samples ?? 11);
  if (!Number.isInteger(requested) || requested < 1 || requested > 50) throw Error("Expected 1 to 50 samples");
  const start = new Date().toISOString();
  const out = join(root, "target/ci-evidence/performance", start.replaceAll(":", "-"));
  await mkdir(out, {recursive:true});
  const revision = git("rev-parse","HEAD");
  const dirty = Boolean(git("status","--porcelain"));
  const exe = desktopTestBinary(options.offline);
  execFileSync(process.execPath,[join(desktop,"node_modules/vite/bin/vite.js"),"build"],{cwd:desktop,stdio:"inherit"});
  const bundle = join(desktop,"dist/assets");
  const input = join(root, "crates/transcription-core/tests/fixtures/speech-16k-mono.wav");
  const environment = {
    runner: options.runner ?? "local", os: release(), arch: process.arch,
    cpu: cpus()[0].model.trim(), cores: cpus().length, ramGiB: Math.round(totalmem()/2**30),
    profile:"ci", rust: execFileSync("rustc",["--version"],{encoding:"utf8"}).trim(),
    scenario:1, speech: !!options.speech, meetingSeconds:60, notes:5000, queries:50,
    ...(options.speech ? { audioSha256: await digest(input), modelName:"whisper-base", threads:4 } : {}),
  };
  const report = { version:1,revision,dirty,start,attempt:attempt(),environment,requested,
    executableSha256: await digest(exe), bundleAssets: (await readdir(bundle)).sort(), samples:[],
    download: "Excluded. No download requested.", installed:false, complete:false };
  const save = () => writeFile(join(out, "report.json"), JSON.stringify(report,null,2)+"\n");
  console.log("Evidence:",relative(root,out));
  await save();
  for (let i=0;i<requested;i++) {
    let phase;
    const sample = async id => {
      phase = id;
      report.pending = {observation:i+1, phase};
      await save();
      return once(exe,id,out);
    };
    try {
      const {webview,...launch} = await sample("launch");
      const {seconds,stopUs} = await sample("stop");
      const {notes,querySamplesUs} = await sample("search");
      if (seconds !== environment.meetingSeconds || notes !== environment.notes ||
          !Array.isArray(querySamplesUs) || querySamplesUs.length !== environment.queries) throw Error("Unexpected input dimensions");
      const query = describe(querySamplesUs);
      const data = {...launch,stopUs,searchUs:query.median,searchP90Us:query.p90};
      const identity = {webview};
      if (options.speech) {
        const {model,runtime,audioMs,...speech} = await sample("speech");
        Object.assign(identity,{model,runtime,audioMs});
        Object.assign(data,speech);
      }
      // Validate the current observation before appending it to the report.
      metrics({environment,samples:[data]});
      for (const [k,v] of Object.entries(identity)) {
        if (i && environment[k] !== v) throw Error("Runtime changed during run: "+k);
        environment[k] = v;
      }
      console.log("Observation",i+1,JSON.stringify(data));
      report.samples.push({...data,querySamplesUs});
      delete report.pending;
      await save();
    } catch (error) {
      const failure = error.failure ?? {reason:"observation-validation-or-setup"};
      report.failure = {observation:i+1, phase, ...failure};
      delete report.pending;
      report.end = new Date().toISOString();
      await save();
      throw error;
    }
  }
  report.end = new Date().toISOString();
  report.sourceChanged = git("rev-parse","HEAD") !== revision || report.executableSha256 !== await digest(exe);
  report.dirty ||= Boolean(git("status","--porcelain"));
  report.metrics = metrics(report);
  report.complete = !report.sourceChanged;
  await save();
  if (!report.complete) throw Error("The revision or executable changed during the run");
  console.table(report.metrics);
  if (options.baseline || options.baselines) {
    if (options.baseline) {
      report.comparison = compare(await read(options.baseline),report);
    } else {
      const files = (await readdir(options.baselines)).filter(file => file.endsWith(".json"));
      report.comparison = matchBaseline(await Promise.all(files.map(file => read(join(options.baselines,file)))),report);
    }
    await save();
    console.log("Comparison:", report.comparison.status);
    if (report.comparison.changes) console.table(report.comparison.changes);
    if (report.comparison.status === "unbaselined" && options.baselines && !options.strict) {
      console.warn("::warning::Measurements only. Review a baseline for this exact environment before release.");
    } else if (report.comparison.status !== "pass") process.exitCode = 1;
  }
}

if (isEntryPoint(import.meta.url)) {
  const { values } = parseArgs({options:{
    speech: {type:"boolean"}, offline:{type:"boolean"}, samples:{type:"string"},
    baseline:{type:"string"},baselines:{type:"string"},runner:{type:"string"},strict:{type:"boolean"},
  }});
  if (values.baseline && values.baselines) throw Error("Choose --baseline or --baselines");
  if (values.strict && !values.baseline && !values.baselines) throw Error("--strict requires a comparison");
  await measure(values);
}
