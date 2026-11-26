import assert from "node:assert/strict";
import { test } from "node:test";
import { startSummaryMock } from "./summary-mock.mjs";

test("the private summary fixture stays available after unrelated or invalid requests", async () => {
  const mock = await startSummaryMock();
  try {
    const endpoint = mock.base + "/chat/completions";
    const post = (url, body) => fetch(url, { method: "POST", body });
    assert.equal((await post(new URL("/v1/chat/completions", endpoint), "{}")).status, 404);
    assert.equal((await fetch(endpoint)).status, 404);
    assert.equal((await post(endpoint, "invalid")).status, 400);
    assert.equal((await post(endpoint, "{}")).status, 400);
    assert.equal(mock.requests, 0);
    const actual = await post(endpoint, JSON.stringify({ model: "fixture", messages: [{ content: "[s1]" }] }));
    assert.equal(actual.status, 200);
    const summary = JSON.parse((await actual.json()).choices[0].message.content);
    assert.deepEqual(summary.overview[0].sources, ["s1"]);
    assert.equal(mock.requests, 1);
  } finally { await mock.close(); }
});
