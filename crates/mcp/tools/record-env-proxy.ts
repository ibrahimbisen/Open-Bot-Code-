// biome-ignore-all lint: fixture recorder script, run by hand.
// Records tests/fixtures/env-proxy.json (in crates/mcp): which way Node's own `fetch` sends a request when the process
// starts with `NODE_USE_ENV_PROXY=1` (Node 24, as Electron main in the e2e harness) and the proxy variables
// (`HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`, lower and upper case). Each case runs a fresh `node` with only those
// variables, against a local target server and a local proxy on 127.0.0.1 (nothing leaves the machine): the outcome is
// `direct` (the target answered), `proxy GET <url>` (the proxy got the request in absolute form) or
// `proxy CONNECT <host:port>` (the proxy was asked for a tunnel; it refuses it). The ports are written as `TARGET`
// and `PROXY`.
//
// Run from the repo root (Node 24):
//   . $OBC/tools/env.sh; $OBC/tools/heavy.sh node_modules/.bin/tsx crates/mcp/tools/record-env-proxy.ts
import { spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const seen: string[] = [];
const target = createServer((_request, response) => {
  response.end("direct");
});
const proxy = createServer((request, response) => {
  seen.push(`proxy ${request.method} ${request.url}`);
  response.end("proxied");
});
proxy.on("connect", (request, socket) => {
  seen.push(`proxy CONNECT ${request.url}`);
  socket.end("HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
});
const listen = (server: ReturnType<typeof createServer>) =>
  new Promise<number>((resolve) =>
    server.listen(0, "127.0.0.1", () => resolve((server.address() as AddressInfo).port)),
  );
const targetPort = await listen(target);
const proxyPort = await listen(proxy);

const PROXY = `http://127.0.0.1:${proxyPort}`;
interface Case {
  name: string;
  env: Record<string, string>;
  url: string;
}
const http = (host: string) => `http://${host}:${targetPort}/x?y=1`;
const cases: Case[] = [
  { name: "no switch", env: { HTTP_PROXY: PROXY }, url: http("127.0.0.1") },
  { name: "switch 0", env: { NODE_USE_ENV_PROXY: "0", HTTP_PROXY: PROXY }, url: http("127.0.0.1") },
  { name: "switch true", env: { NODE_USE_ENV_PROXY: "true", HTTP_PROXY: PROXY }, url: http("127.0.0.1") },
  { name: "HTTP_PROXY", env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY }, url: http("127.0.0.1") },
  { name: "http_proxy", env: { NODE_USE_ENV_PROXY: "1", http_proxy: PROXY }, url: http("localhost") },
  {
    name: "empty lower wins",
    env: { NODE_USE_ENV_PROXY: "1", http_proxy: "", HTTP_PROXY: PROXY },
    url: http("127.0.0.1"),
  },
  { name: "HTTPS_PROXY only, http url", env: { NODE_USE_ENV_PROXY: "1", HTTPS_PROXY: PROXY }, url: http("127.0.0.1") },
  {
    name: "NO_PROXY host",
    env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, NO_PROXY: "127.0.0.1" },
    url: http("127.0.0.1"),
  },
  {
    name: "no_proxy lower",
    env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, no_proxy: "localhost" },
    url: http("localhost"),
  },
  {
    name: "NO_PROXY other host",
    env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, NO_PROXY: "localhost" },
    url: http("127.0.0.1"),
  },
  {
    name: "NO_PROXY upper case",
    env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, NO_PROXY: "LOCALHOST" },
    url: http("localhost"),
  },
  {
    name: "NO_PROXY port match",
    env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, NO_PROXY: `127.0.0.1:${targetPort}` },
    url: http("127.0.0.1"),
  },
  {
    name: "NO_PROXY port other",
    env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, NO_PROXY: "127.0.0.1:1" },
    url: http("127.0.0.1"),
  },
  { name: "NO_PROXY star", env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, NO_PROXY: "*" }, url: http("127.0.0.1") },
  {
    name: "NO_PROXY dot suffix",
    env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, NO_PROXY: ".0.0.1" },
    url: http("127.0.0.1"),
  },
  {
    name: "NO_PROXY star suffix",
    env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, NO_PROXY: "*.0.1" },
    url: http("127.0.0.1"),
  },
  {
    name: "NO_PROXY bare suffix",
    env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, NO_PROXY: "0.0.1" },
    url: http("127.0.0.1"),
  },
  {
    name: "NO_PROXY list",
    env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, NO_PROXY: "example.test, 127.0.0.1" },
    url: http("127.0.0.1"),
  },
  {
    name: "NO_PROXY spaces",
    env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, NO_PROXY: "example.test 127.0.0.1" },
    url: http("127.0.0.1"),
  },
  { name: "NO_PROXY empty", env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, NO_PROXY: "" }, url: http("127.0.0.1") },
  // Only local names: a request that goes direct by mistake stays on this machine.
  {
    name: "https via HTTPS_PROXY",
    env: { NODE_USE_ENV_PROXY: "1", HTTPS_PROXY: PROXY },
    url: `https://localhost:${targetPort}/a`,
  },
  {
    name: "https via HTTP_PROXY",
    env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY },
    url: `https://127.0.0.1:${targetPort}/a`,
  },
  {
    name: "https via https_proxy",
    env: { NODE_USE_ENV_PROXY: "1", https_proxy: PROXY },
    url: `https://localhost:${targetPort}/a`,
  },
  {
    name: "https NO_PROXY",
    env: { NODE_USE_ENV_PROXY: "1", HTTPS_PROXY: PROXY, NO_PROXY: "localhost" },
    url: `https://localhost:${targetPort}/a`,
  },
  {
    name: "http default port kept",
    env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, NO_PROXY: "localhost:81" },
    url: "http://localhost/a",
  },
  {
    name: "http default port skipped",
    env: { NODE_USE_ENV_PROXY: "1", HTTP_PROXY: PROXY, NO_PROXY: "localhost:80" },
    url: "http://localhost/a",
  },
];

// The child: one fetch, its outcome on stdout as JSON.
const child = `
fetch(process.argv[1], { signal: AbortSignal.timeout(5000) })
  .then(async (response) => console.log(JSON.stringify({ status: response.status, body: await response.text() })))
  .catch((error) => console.log(JSON.stringify({ error: String(error?.message), cause: String(error?.cause?.message ?? error?.cause?.code ?? "") })));
`;

function run(entry: Case): Promise<Record<string, unknown>> {
  return new Promise((resolve) => {
    const env = { PATH: process.env.PATH ?? "", HOME: process.env.HOME ?? "", ...entry.env };
    const node = spawn(process.execPath, ["-e", child, entry.url], { env, stdio: ["ignore", "pipe", "ignore"] });
    let text = "";
    node.stdout.on("data", (chunk: Buffer) => {
      text += chunk.toString("utf8");
    });
    node.on("exit", () => resolve(JSON.parse(text.trim() || "{}")));
  });
}

const port = (text: string) => text.replaceAll(String(targetPort), "TARGET").replaceAll(String(proxyPort), "PROXY");
const records = [];
for (const entry of cases) {
  seen.length = 0;
  const answer = await run(entry);
  const outcome = seen.length > 0 ? seen.join("; ") : answer.body === "direct" ? "direct" : `failed: ${answer.error}`;
  records.push({
    name: entry.name,
    env: Object.fromEntries(Object.entries(entry.env).map(([key, value]) => [key, port(value)])),
    url: port(entry.url),
    outcome: port(outcome),
  });
}
writeFileSync(join(out, "env-proxy.json"), `${JSON.stringify({ node: process.version, cases: records }, null, 2)}\n`);
console.log(`env-proxy: ${records.length} cases (${process.version})`);
target.close();
proxy.close();
