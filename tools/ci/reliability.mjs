// Read-only GitHub Actions history. A successful rerun never replaces the
// job/step outcomes of attempt one. Keep partial and failed runs in order.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { isEntryPoint } from "./entry.mjs";

const required = {
  "Select checks": [],
  Contracts: ["Integration parity", "Settings keys are reachable", "Created windows have capabilities"],
  Frontend: ["React hook ordering and dependencies", "Typecheck", "TypeScript tests", "Build"],
  "Rust (windows-latest)": [
    "Check direct Rust dependencies", "Format", "Clippy", "Test",
    "Screenshot insertion on a private window station (Windows)",
    "Clippy (Tauri IPC boundary)", "Test (Tauri IPC boundary)",
    "Native Windows WebView checks", "Measure Windows app performance",
  ],
  "Bundled dependency notices": [],
};

// Only the three smaller selections produced by changes.mjs may be
// excluded. Missing jobs, partial coverage within a job, cancellations
// and failed first attempts remain visible and interrupt the sequence.
function selection(jobs) {
  const state = name => jobs.find(job => job.name === name)?.conclusion;
  if (state("Select checks") !== "success" || state("Contracts") !== "success") return "full";
  const extra = ["Frontend","Rust (windows-latest)","Bundled dependency notices"].map(state);
  if (!extra.every(value => value === "skipped" || value === "success")) return "full";
  const subset = extra.map(value => Number(value !== "skipped")).join("");
  return ({"000":"contracts","001":"notices","011":"native"})[subset] ?? "full";
}

export function describeRun(run, response) {
  const jobs = response.jobs ?? [];
  if (!jobs.length || response.total_count !== jobs.length || jobs.some(job =>
    job.run_attempt !== 1 || job.run_id !== run.databaseId)) throw Error("Incomplete attempt one: " + run.url);
  const missing = [];
  const scope = run.event === "pull_request" ? selection(jobs) : "browser";
  if (run.event === "pull_request") {
    for (const [name, steps] of Object.entries(required)) {
      const job = jobs.find(item => item.name === name);
      if (scope !== "full" && job?.conclusion === "skipped") continue;
      if (!job || job.conclusion === "skipped") missing.push(name);
      else for (const title of steps) {
        const step = job.steps.find(item => item.name === title);
        if (!step || step.conclusion === "skipped") missing.push(name+" / "+title);
      }
    }
  } else if (run.event === "schedule") {
    if (!jobs.some(job => job.steps.some(s => s.name === "Run the checks" && s.conclusion !== "skipped"))) {
      missing.push("Run the checks");
    }
  } else throw Error("Unknown run type");
  const failed = [], skipped = [], layout = [];
  for (const job of [...jobs].sort((a,b) => a.name.localeCompare(b.name))) {
    if (job.conclusion === "skipped") { skipped.push(job.name); continue; }
    const names = [];
    if (job.conclusion !== "success") failed.push(job.name+" ("+(job.conclusion ?? "unfinished")+")");
    for (const step of job.steps) {
      if (step.conclusion === "skipped") skipped.push(job.name+" / "+step.name);
      else {
        names.push(step.name);
        if (step.conclusion !== "success") failed.push(job.name+" / "+step.name);
      }
    }
    layout.push([job.name, names]);
  }
  const signature = createHash("sha256").update(JSON.stringify([run.event,layout])).digest("hex").slice(0,12);
  return { id: run.databaseId, date:run.createdAt, revision:run.headSha, link:run.url+"/attempts/1",
    attempts:run.attempt, latest:run.conclusion, event:run.event, scope, failed, skipped, missing, signature,
    passing:failed.length === 0 && missing.length === 0 && run.status === "completed" &&
      run.conclusion === "success" && run.attempt === 1 };
}

function comparable(row) {
  return !row.passing || row.scope === "full" || row.scope === "browser";
}

export function consecutive(runs) {
  const ids = new Set(runs.map(r=>r.id));
  const recent = runs.filter(comparable).slice(0,20);
  if (ids.size !== runs.length || runs.some((row,i) => i>0 && row.date > runs[i-1].date)) {
    throw Error("Expected unique runs newest first");
  }
  let count = 0;
  for (const row of recent) {
    if (!row.passing || row.signature !== recent[0].signature) break;
    count++;
  }
  return count;
}

export function markdown(title, runs) {
  const skipped = [...new Set(runs.flatMap(row=>row.skipped))];
  const lines = ["# " + title, "", "Consecutive first-attempt passes with matching steps in this sample total " + consecutive(runs) +
    ". Review attempts, runner versions and test inventories before sign-off. " +
    "A matching job and step list alone cannot establish equal coverage. A rerun needs investigation even if the latest attempt passed.",
    "", "Successful narrower PRs are recorded and excluded. An unexplained failure or cancellation interrupts the sequence.",
    "", "| First attempt | UTC date | Revision | Scope | Jobs and steps | Attempts | Latest | First-attempt issues |",
    "|---|---|---|---|---|---:|---|---|"];
  for (const run of runs) {
    const issues = [...run.failed, ...run.missing.map(s=>"Missing "+s)];
    if (run.attempts > 1) issues.push("Review rerun");
    lines.push("| ["+run.id+"]("+run.link+") | "+run.date.slice(0,10)+" | `"+run.revision.slice(0,12)+
      "` | "+run.scope+" | "+run.signature+" | "+run.attempts+" | "+run.latest+" | "+
      (issues.join(", ").replaceAll("|","/") || "None recorded")+" |");
  }
  lines.push("", "## Skips in the sampled history", "");
  if (!skipped.length) lines.push("No skipped job or step was reported.");
  for (const item of skipped) {
    const ids = runs.filter(row=>row.skipped.includes(item)).map(row=>row.id);
    lines.push("- " + item + " (" + (ids.length === runs.length ? "all sampled runs" : ids.join(", ")) + ")");
  }
  return lines.join("\n")+"\n";
}

function gh(args) {
  return JSON.parse(execFileSync("gh",args,{encoding:"utf8", windowsHide:true, maxBuffer:16*1024*1024}));
}

function collect(repo, browser) {
  const workflow = browser ? "visual-checks.yml" : "ci.yml";
  const event = browser ? "schedule" : "pull_request";
  const history = gh(["run","list","--repo",repo,"--workflow",workflow,"--event",event,"--limit",browser ? "20" : "100",
    "--json","databaseId,attempt,event,status,conclusion,headSha,createdAt,url"]);
  const rows = [];
  for (const run of history) {
    if (run.event !== event || !Number.isSafeInteger(run.databaseId)) throw Error("Unexpected run");
    const page = gh(["api","repos/"+repo+"/actions/runs/"+run.databaseId+"/attempts/1/jobs?per_page=100"]);
    rows.push(describeRun(run,page));
    if (rows.filter(comparable).length >= 20) break;
  }
  return rows;
}

if (isEntryPoint(import.meta.url)) {
  const {values} = parseArgs({options:{
    repo:{type:"string",default:"Knegis/KnegisWhisper"},strict:{type:"boolean"},
  }});
  if (!/^[\w.-]+\/[\w.-]+$/.test(values.repo)) throw Error("Expected owner/repository");
  const directory = join("target","ci-evidence","history",new Date().toISOString().replaceAll(":","-"));
  mkdirSync(directory,{recursive:true});
  console.log("Evidence:",directory);
  for (const key of ["pr","browser"]) {
    const runs = collect(values.repo,key === "browser");
    writeFileSync(join(directory,key+".json"), JSON.stringify(runs,null,2)+"\n");
    writeFileSync(join(directory,key+".md"),markdown(key === "pr" ? "Pull request CI" : "Scheduled browser checks", runs));
    console.log(key, runs.length, "available,",consecutive(runs),"consecutive comparable first passes");
    // The twenty-run criterion applies to comparable PRs. Scheduled browser
    // history is a separate investigation, never padding for the PR count.
    if (values.strict && key === "pr" && consecutive(runs) !== 20) process.exitCode = 1;
  }
}
