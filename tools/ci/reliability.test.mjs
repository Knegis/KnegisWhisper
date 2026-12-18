import assert from "node:assert/strict";
import test from "node:test";
import { consecutive, describeRun, markdown } from "./reliability.mjs";

const run = {databaseId:24, createdAt:"2026-01-02T00:00:00Z", headSha:"f".repeat(40),
  event:"schedule", attempt:1, status:"completed", conclusion:"success", url:"https://github.com/example/project/actions/runs/24"};
const step = {name:"Run the checks",conclusion:"success"};
const job = {name:"Browser checks",run_id:24,run_attempt:1,conclusion:"success",steps:[step]};
const response = {total_count:1,jobs:[job]};

test("A successful rerun retains failed first-attempt jobs and links", () => {
  const first = {...job,conclusion:"failure",steps:[{...step,conclusion:"failure"}]};
  const row = describeRun({...run,attempt:2},{...response,jobs:[first]});
  assert.equal(row.passing,false);
  assert.match(markdown("Example",[row]),/24\/attempts\/1.*Browser checks \/ Run the checks.*Review rerun/);
  assert.equal(describeRun({...run,attempt:2},response).passing,false);
});

test("Do not credit missing checks or partial attempt data", () => {
  const skipped = describeRun(run,{...response,jobs:[{...job,conclusion:"skipped",steps:[]}]});
  assert.equal(skipped.passing,false);
  assert.deepEqual(skipped.missing,["Run the checks"]);
  assert.deepEqual(skipped.skipped,["Browser checks"]);
  assert.equal(describeRun({...run,event:"pull_request"},response).passing,false);
  assert.throws(()=>describeRun(run,{...response,total_count:2}),/Incomplete/);
  assert.throws(()=>describeRun(run,{...response,jobs:[{...job,run_attempt:2}]}),/Incomplete/);
  assert.throws(()=>describeRun({...run,databaseId:23},response),/Incomplete/);
});

test("A changed check list, duplicate, skipped run or gap cannot fill the twenty-run sample", () => {
  const row = describeRun(run,response);
  const rows = Array.from({length:20},(_,i)=>({...row,id:24-i}));
  assert.equal(consecutive(rows),20);
  assert.equal(consecutive([]),0);
  assert.throws(()=>consecutive([row,row]),/unique/);
  assert.throws(()=>consecutive([row,{...row,id:27,date:"2026-02-01"}]),/newest/);
  const updated = describeRun(run,{...response,jobs:[{...job,steps:[step,{...step,name:"Additional"}]}]});
  assert.equal(consecutive([updated,...rows.slice(1)]),1);
  rows[4].passing = false;
  assert.equal(consecutive(rows),4);
});
