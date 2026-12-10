// Records what Node's fetch (the one the Electron main process runs) does with the request that kimi-usage.ts and
// kimi-sign-in-check.ts send, against a local server, into tests/fixtures/kimi-node-fetch.json for kimi_account.rs.
// Run with Node (not Bun: its fetch and Response.json() differ): node crates/providers/tests/ts/record-node-fetch.mjs
import { writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { resolve } from "node:path";

const routes = {
  "/ok": (request, response) => {
    response.writeHead(200, { "Content-Type": "application/json" });
    response.end(JSON.stringify({ authorization: request.headers.authorization, accept: request.headers.accept, agent: request.headers["user-agent"] }));
  },
  "/bom": (_request, response) => {
    response.writeHead(200);
    response.end(Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from('{"a":1}')]));
  },
  "/double-bom": (_request, response) => {
    response.writeHead(200);
    response.end(Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf, 0xef, 0xbb, 0xbf]), Buffer.from('{"a":1}')]));
  },
  "/empty": (_request, response) => {
    response.writeHead(200);
    response.end();
  },
  "/spaces": (_request, response) => {
    response.writeHead(200);
    response.end(" \n\t ");
  },
  "/latin1": (_request, response) => {
    response.writeHead(200);
    response.end(Buffer.from([0x22, 0xe9, 0x22]));
  },
  "/status-500": (_request, response) => {
    response.writeHead(500);
    response.end("broken");
  },
  "/status-401": (_request, response) => {
    response.writeHead(401);
    response.end();
  },
  "/redirect": (_request, response) => {
    response.writeHead(302, { Location: "/ok" });
    response.end();
  },
  "/redirect-no-location": (_request, response) => {
    response.writeHead(307);
    response.end();
  },
  "/redirect-301": (_request, response) => {
    response.writeHead(301, { Location: "https://example.invalid/" });
    response.end();
  },
  "/not-modified": (_request, response) => {
    response.writeHead(304);
    response.end();
  },
  "/multiple-choices": (_request, response) => {
    response.writeHead(300, { Location: "/ok" });
    response.end("{}");
  },
  "/slow-head": (_request, response) => {
    setTimeout(() => {
      response.writeHead(200);
      response.end("{}");
    }, 1_500);
  },
  "/slow-body": (_request, response) => {
    response.writeHead(200, { "Content-Length": "20" });
    response.write('{"a":');
    setTimeout(() => response.end('1             }'), 1_500);
  },
  "/cut-body": (_request, response) => {
    response.writeHead(200, { "Content-Length": "100" });
    response.write('{"a":');
    setTimeout(() => response.socket?.destroy(), 50);
  },
};

const server = createServer((request, response) => {
  const route = routes[new URL(request.url ?? "/", "http://localhost").pathname];
  if (route) route(request, response);
  else {
    response.writeHead(404);
    response.end();
  }
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const port = server.address().port;

const closed = createServer();
await new Promise((done) => closed.listen(0, "127.0.0.1", done));
const closedPort = closed.address().port;
await new Promise((done) => closed.close(done));

const TIMEOUT_MS = 500;
async function get(url, readBody) {
  try {
    const response = await fetch(url, {
      headers: { Authorization: "Bearer tok-node", Accept: "application/json" },
      redirect: "error",
      signal: AbortSignal.timeout(TIMEOUT_MS),
    });
    if (!readBody) {
      await response.body?.cancel();
      return { status: response.status };
    }
    try {
      return { status: response.status, json: await response.json() };
    } catch (error) {
      return { status: response.status, bodyError: { name: error.name, message: error.message } };
    }
  } catch (error) {
    return { error: { name: error.name, message: error.message } };
  }
}

const cases = [];
for (const path of Object.keys(routes)) {
  for (const readBody of [true, false]) cases.push({ path, readBody, ...(await get(`http://127.0.0.1:${port}${path}`, readBody)) });
}
cases.push({ path: "closed", readBody: true, ...(await get(`http://127.0.0.1:${closedPort}/`, true)) });
server.closeAllConnections();
server.close();

const fixture = { node: process.version, timeoutMs: TIMEOUT_MS, cases };
writeFileSync(resolve(import.meta.dirname, "../fixtures/kimi-node-fetch.json"), `${JSON.stringify(fixture, null, 1)}\n`);
console.log("wrote", cases.length, "cases with Node", process.version);
