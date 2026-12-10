// biome-ignore-all lint: fixture recorder script, run by hand; it feeds loose JSON to the code under test.
// Records tests/fixtures/mcp-probe.json (in crates/mcp): what the REAL `inspectMcpServer` and `callMcpServerTool`
// (`src/backend/mcp-probe.ts`, MCP SDK client) give against the local mock servers of `mock-mcp-server.mjs`: a
// program on stdin/stdout (`node mock-mcp-server.mjs stdio <mode>`) and web servers on 127.0.0.1. The port of the web
// mock is written as `PORT` in the fixture. No sign-in (`oauth` undefined); the sign-in place is set per case.
//
// Run from the repo root (Node 24, as Electron main):
//   . $OBC/tools/env.sh; $OBC/tools/heavy.sh node_modules/.bin/tsx crates/mcp/tools/record-probe.ts
import { type ChildProcess, spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const { inspectMcpServer, callMcpServerTool } = await import("../../../src/backend/mcp-probe");
const { NO_MCP_TOOL_RUNTIMES } = await import("../../../src/backend/mcp-provider-shapes");
const { Effect } = await import("effect");

const here = dirname(fileURLToPath(import.meta.url));
const mock = join(here, "mock-mcp-server.mjs");
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const web: ChildProcess = spawn(process.execPath, [mock, "http"], { stdio: ["ignore", "pipe", "inherit"] });
const port = await new Promise<number>((resolve, reject) => {
  web.stdout?.on("data", (chunk: Buffer) => {
    const found = /PORT (\d+)/u.exec(chunk.toString("utf8"));
    if (found) resolve(Number(found[1]));
  });
  web.on("exit", () => reject(new Error("mock server stopped")));
});

// A port that nothing listens on: a server is opened and closed again.
const { createServer } = await import("node:net");
const closed = await new Promise<number>((resolve) => {
  const server = createServer();
  server.listen(0, "127.0.0.1", () => {
    const address = server.address();
    server.close(() => resolve(typeof address === "object" && address ? address.port : 0));
  });
});

const base = {
  id: "s1",
  enabled: true,
  command: "",
  args: [] as string[],
  env: [] as { key: string; value: string }[],
  envPassthrough: [] as string[],
  workingDirectory: "",
  url: "",
  headers: [] as { key: string; value: string }[],
};
const program = (mode: string, extra: Record<string, unknown> = {}) => ({
  ...base,
  name: `program-${mode}`,
  transport: "stdio",
  command: "node",
  args: ["MOCK", "stdio", mode],
  ...extra,
});
const site = (path: string, extra: Record<string, unknown> = {}) => ({
  ...base,
  name: `site-${path.replace(/\W+/gu, "-")}`,
  transport: "http",
  url: `http://127.0.0.1:PORT/${path}`,
  ...extra,
});

interface Case {
  name: string;
  op: "inspect" | "call";
  config: Record<string, unknown>;
  timeoutMs?: number;
  place?: "here" | "host" | null;
  tool?: string;
  args?: Record<string, unknown>;
}

const cases: Case[] = [
  { name: "stdio-ok", op: "inspect", config: program("ok") },
  { name: "stdio-pages", op: "inspect", config: program("pages") },
  { name: "stdio-many", op: "inspect", config: program("many") },
  { name: "stdio-bad-line", op: "inspect", config: program("bad-line") },
  { name: "stdio-list-error", op: "inspect", config: program("list-error") },
  {
    name: "stdio-exit",
    op: "inspect",
    config: program("exit", { env: [{ key: "API_TOKEN", value: "secret-token-123" }] }),
  },
  { name: "stdio-npm-fail", op: "inspect", config: program("npm-fail") },
  { name: "stdio-long-exit", op: "inspect", config: program("long-exit") },
  { name: "stdio-quiet-exit", op: "inspect", config: program("quiet-exit") },
  { name: "stdio-exit-after-init", op: "inspect", config: program("exit-after-init") },
  { name: "stdio-silent", op: "inspect", config: program("silent"), timeoutMs: 1500 },
  {
    name: "stdio-missing",
    op: "inspect",
    config: program("ok", { command: "codebot-no-such-command-4711", args: [] }),
  },
  {
    name: "stdio-bridge-exit",
    op: "inspect",
    config: program("quiet-exit", {
      args: ["MOCK", "stdio", "quiet-exit", "mcp-remote", "https://mcp.example.com/x?y=1"],
    }),
  },
  { name: "http-json", op: "inspect", config: site("json") },
  { name: "http-sse", op: "inspect", config: site("sse") },
  { name: "http-sse-split", op: "inspect", config: site("sse-split") },
  { name: "http-session", op: "inspect", config: site("session") },
  { name: "http-404", op: "inspect", config: site("404") },
  { name: "http-500", op: "inspect", config: site("500") },
  { name: "http-html", op: "inspect", config: site("html") },
  { name: "http-401-bearer", op: "inspect", config: site("401-bearer") },
  { name: "http-401-bearer-here", op: "inspect", config: site("401-bearer"), place: "here" },
  { name: "http-401-bearer-host", op: "inspect", config: site("401-bearer"), place: "host" },
  { name: "http-401-basic", op: "inspect", config: site("401-basic") },
  { name: "http-401-basic-here", op: "inspect", config: site("401-basic"), place: "here" },
  { name: "http-403", op: "inspect", config: site("403") },
  { name: "http-403-here", op: "inspect", config: site("403"), place: "here" },
  // A 403 without a key: the server's protected resource metadata names an authorization server (a sign-in offer).
  { name: "http-403-oauth-here", op: "inspect", config: site("403-oauth"), place: "here" },
  { name: "http-403-oauth-host", op: "inspect", config: site("403-oauth"), place: "host" },
  { name: "http-403-oauth-none-here", op: "inspect", config: site("403-oauth-none"), place: "here" },
  {
    name: "http-403-oauth-keyed",
    op: "inspect",
    config: site("403-oauth", { headers: [{ key: "Authorization", value: "Bearer k" }] }),
    place: "here",
  },
  {
    name: "http-key-wrong",
    op: "inspect",
    config: site("key", { headers: [{ key: "Authorization", value: "wrong-key" }] }),
  },
  {
    name: "http-key-right",
    op: "inspect",
    config: site("key", { headers: [{ key: "Authorization", value: "Bearer right-key" }] }),
  },
  {
    name: "http-key-header-secret",
    op: "inspect",
    config: site("key", { headers: [{ key: "Authorization", value: "Bearer wrong-but-secret" }] }),
  },
  { name: "http-slow", op: "inspect", config: site("slow"), timeoutMs: 1500 },
  // A server of the stateless protocol only: the classic handshake gets HTTP 400, the modern client's retry counts.
  { name: "http-modern", op: "inspect", config: site("modern", { headers: [{ key: "X-Team", value: "a" }] }) },
  { name: "http-modern-sse", op: "inspect", config: site("modern-sse") },
  { name: "http-modern-refused", op: "inspect", config: site("modern-old") },
  { name: "http-modern-here", op: "inspect", config: site("modern"), place: "here" },
  { name: "http-refused", op: "inspect", config: { ...site("x"), url: "http://127.0.0.1:1/mcp" } },
  { name: "http-closed", op: "inspect", config: { ...site("x"), url: "http://127.0.0.1:CLOSED/mcp" } },
  { name: "http-bad-scheme", op: "inspect", config: { ...site("x"), url: "ftp://127.0.0.1/mcp" } },
  { name: "call-stdio", op: "call", config: program("ok"), tool: "alpha", args: { a: 1, b: "é" } },
  { name: "call-stdio-fail", op: "call", config: program("ok"), tool: "fail", args: {} },
  {
    name: "call-stdio-missing",
    op: "call",
    config: program("ok", { command: "codebot-no-such-command-4711" }),
    tool: "x",
  },
  { name: "call-http", op: "call", config: site("json"), tool: "beta", args: { q: [1, 2] } },
  { name: "call-http-scope", op: "call", config: site("403-scope"), tool: "beta", args: {} },
  { name: "call-http-404", op: "call", config: site("404"), tool: "beta", args: {} },
];

const live = (value: unknown): any =>
  JSON.parse(
    JSON.stringify(value)
      .replaceAll("CLOSED", String(closed))
      .replaceAll("PORT", String(port))
      .replaceAll('"MOCK"', JSON.stringify(mock)),
  );
const recorded = (value: unknown): unknown =>
  JSON.parse(
    JSON.stringify(value ?? null)
      .replaceAll(String(port), "PORT")
      .replaceAll(String(closed), "CLOSED")
      .replaceAll(mock, "MOCK"),
  );

const steps: unknown[] = [];
for (const step of cases) {
  const config = live(step.config);
  const outcome =
    step.op === "inspect"
      ? await Effect.runPromise(
          inspectMcpServer(config, step.timeoutMs ?? undefined, undefined, undefined, step.place ?? null),
        ).catch((error: unknown) => ({ thrown: String(error) }))
      : await Effect.runPromise(
          callMcpServerTool(config, step.tool ?? "", step.args ?? {}, NO_MCP_TOOL_RUNTIMES),
        ).catch((error: unknown) => ({ thrown: String(error) }));
  steps.push({ ...step, outcome: recorded(outcome) });
  console.log(step.name, JSON.stringify(recorded(outcome)).slice(0, 200));
}
web.kill();

writeFileSync(join(out, "mcp-probe.json"), `${JSON.stringify({ steps }, null, 2)}\n`);
console.log(`${steps.length} steps -> ${join(out, "mcp-probe.json")}`);
process.exit(0);
