import { randomBytes } from "node:crypto";
import { createServer } from "node:http";

/** A private, bounded fixture endpoint for a single summary smoke run. */
export async function startSummaryMock() {
  const prefix = "/" + randomBytes(32).toString("base64url") + "/v1";
  let requests = 0;
  const server = createServer(async (req, res) => {
    try {
      if (req.method !== "POST" || req.url !== prefix + "/chat/completions") {
        res.writeHead(404).end();
        return;
      }
      const chunks = [];
      let bytes = 0;
      for await (const chunk of req) {
        bytes += chunk.length;
        if (bytes > 1024 * 1024) {
          res.writeHead(413).end();
          return;
        }
        chunks.push(chunk);
      }
      const body = JSON.parse(Buffer.concat(chunks).toString("utf8"));
      const source = Array.isArray(body?.messages) && body.messages.at(-1)?.content;
      if (typeof source !== "string" || typeof body.model !== "string") {
        res.writeHead(400).end();
        return;
      }
      requests++;
      const refs = [...source.matchAll(/\[(s\d+)\]|"(s\d+)"/g)].map(m => m[1] ?? m[2]);
      const sources = [...new Set(refs)].slice(0, 2);
      if (body.model === "delayed") await new Promise(done => setTimeout(done, 3000));
      const summary = { language: "sv", overview: [{ text: "Teamet diskuterade lanseringen.", sources }],
        decisions: [{ text: "Lanseringen flyttas till oktober.", sources }], actions: [{ text: "Åsa skickar rapporten på fredag.", sources }], questions: [] };
      const reply = body.model === "bad" ? "not JSON" : JSON.stringify(summary);
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ choices: [{ finish_reason: "stop", message: { content: reply } }] }));
    } catch {
      if (!res.destroyed && !res.headersSent) res.writeHead(400).end();
    }
  });
  await new Promise((done, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", done);
  });
  return {
    base: `http://127.0.0.1:${server.address().port}${prefix}`,
    get requests() { return requests; },
    close: () => new Promise((done, reject) => server.close(error => error ? reject(error) : done())),
  };
}
