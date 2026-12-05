import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fetchPinnedArchive } from "./fetch-pinned-archive.mjs";

async function fixture(t, reply) {
  const dir = await mkdtemp(join(tmpdir(), "dawnsight-download-"));
  const bytes = Buffer.from("signed test archive sample".repeat(64));
  const requests = [];
  const server = createServer((req, res) => {
    requests.push(req.headers.range ?? null);
    reply(req, res, bytes, requests.length);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(async () => {
    server.closeAllConnections();
    await new Promise((done) => server.close(done));
    await rm(dir, { recursive: true, force: true });
  });
  return { bytes, requests, args: {
    url: `http://127.0.0.1:${server.address().port}/archive`,
    digest: createHash("sha256").update(bytes).digest("hex"),
    archive: join(dir, "cache", "file.7z"),
    partial: join(dir, "file.part"),
    retryDelayMs: 0,
    attemptSeconds: 10,
  } };
}

test("resumes a broken transfer and verifies the cache on reuse", async (t) => {
  const f = await fixture(t, (req, res, bytes, n) => {
    if (n === 1) {
      res.writeHead(200, { "Content-Length": bytes.length });
      res.write(bytes.subarray(0, 31), () => res.destroy());
      return;
    }
    const start = Number(/^bytes=(\d+)-$/.exec(req.headers.range ?? "")?.[1]);
    if (Number.isNaN(start)) {
      res.writeHead(500).end();
      return;
    }
    res.writeHead(206, {
      "Content-Range": `bytes ${start}-${bytes.length - 1}/${bytes.length}`,
      "Content-Length": bytes.length - start,
    }).end(bytes.subarray(start));
  });
  await fetchPinnedArchive(f.args);
  assert.deepEqual(f.requests, [null, "bytes=31-"]);
  assert.deepEqual(await readFile(f.args.archive), f.bytes);
  await fetchPinnedArchive(f.args);
  assert.equal(f.requests.length, 2);
});

test("recovers from a corrupt cache and a server that does not support resume", async (t) => {
  const f = await fixture(t, (_req, res, bytes) => res.writeHead(200, { "Content-Length": bytes.length }).end(bytes));
  await writeFile(f.args.partial, Buffer.from("other data"));
  const { mkdir } = await import("node:fs/promises");
  await mkdir(join(f.args.archive, ".."));
  await writeFile(f.args.archive, "bad cache");
  await fetchPinnedArchive(f.args);
  assert.deepEqual(f.requests, ["bytes=10-", null]);
  assert.deepEqual(await readFile(f.args.archive), f.bytes);
});

test("never publishes the wrong digest to the cache", async (t) => {
  const f = await fixture(t, (_req, res) => res.end("unexpected content"));
  await assert.rejects(fetchPinnedArchive({ ...f.args, attempts: 1 }), /downloaded and verified/);
  await assert.rejects(readFile(f.args.archive), { code: "ENOENT" });
});
