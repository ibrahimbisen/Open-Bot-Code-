// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/mcp-bridge.json: what the REAL `LocalMcpBridge` (src/backend/local-mcp-bridge.ts) answers to
// the HTTP requests of an agent (AGENT-PROV, `providers/mcp_bridge.rs`).
//
// Each scenario makes sessions on a new bridge (namespaces, the active turn of each session, a shared folder), then
// runs steps: an HTTP request to a session's server (the token of its newest server entry, or none, or a wrong one),
// or a session call (`reached`, `listedWithin`, `dropped`, `renew`, `close`, `setThreadId`). The tool calls go to a
// stand-in for the facade's `#callTool`, which answers by tool name and keeps what it was given.
//
// After each step the file keeps: the HTTP status, the content type, the answer (an SSE stream as its list of messages,
// JSON as itself, else the text), the calls the stand-in got, and the session answers. Ports, tokens, call ids and
// thread ids made by the bridge are written as <port>, <token:n> (n = order of first sight) and <uuid>.
// Run from the repo root:  $OBC/tools/heavy.sh bun crates/agent-host/tools/record-mcp-bridge.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const { Effect } = await import("effect");
const { LocalMcpBridge } = await import(join(root, "src/backend/local-mcp-bridge.ts"));
const { runCauseEffect } = await import(join(root, "src/backend/effect-boundary.ts"));

const TOOLS = [
  {
    type: "function",
    name: "echo",
    description: "Says the arguments back.",
    inputSchema: { type: "object", properties: { text: { type: "string" } } },
  },
  { type: "function", name: "picture", description: "A picture.", inputSchema: { type: "object" } },
  { type: "function", name: "refuse", inputSchema: { type: "object" } },
  { type: "function", name: "explode", inputSchema: { type: "object" } },
];
const OTHER_TOOLS = [{ type: "function", name: "other", inputSchema: { type: "object" } }];

/// What the stand-in answers for a tool.
function answer(tool: string, args: unknown) {
  switch (tool) {
    case "echo":
      return Effect.succeed({ success: true, contentItems: [{ type: "inputText", text: JSON.stringify(args) }] });
    case "picture":
      return Effect.succeed({
        success: true,
        contentItems: [
          { type: "inputText", text: "Here:" },
          { type: "inputImage", imageUrl: "data:image/png;base64,iVBORw0KGgo=" },
          { type: "inputImage", imageUrl: "https://example.test/not-inline.png" },
        ],
      });
    case "refuse":
      return Effect.succeed({ success: false, contentItems: [{ type: "inputText", text: "Not allowed." }] });
    default:
      return Effect.fail({ cause: new Error(`The ${tool} tool broke.`) });
  }
}

const ACCEPT = "application/json, text/event-stream";
const json = (body: unknown) => JSON.stringify(body);
const rpc = (id: number, method: string, params?: unknown) => ({
  jsonrpc: "2.0",
  id,
  method,
  ...(params === undefined ? {} : { params }),
});
const INIT = rpc(1, "initialize", {
  protocolVersion: "2025-06-18",
  capabilities: {},
  clientInfo: { name: "fake-agent", version: "1.0.0" },
});

type Http = {
  op: "http";
  session: string;
  auth?: "token" | "none" | "wrong" | "first";
  method?: string;
  headers?: Record<string, string>;
  body?: string;
  note?: string;
};
type Call = {
  op: "reached" | "listedWithin" | "dropped" | "renew" | "close" | "setThreadId";
  session: string;
  args?: any[];
  note?: string;
};
type Step = Http | Call;
type SessionSpec = {
  name: string;
  thread: string;
  turn: string | null;
  namespaces: { name: string; description?: string; tools: any[] }[];
  directory?: string;
};
type Scenario = { name: string; sessions: SessionSpec[]; steps: Step[] };

const post = (session: string, body: unknown, note: string, extra: Partial<Http> = {}): Http => ({
  op: "http",
  session,
  method: "POST",
  headers: { accept: ACCEPT, "content-type": "application/json", ...(extra.headers ?? {}) },
  body: typeof body === "string" ? body : json(body),
  note,
  ...(extra.auth ? { auth: extra.auth } : {}),
});

const scenarios: Scenario[] = [
  {
    name: "one session",
    sessions: [
      {
        name: "s1",
        thread: "thread-1",
        turn: "turn-1",
        namespaces: [{ name: "codebot", description: "CodeBot tools.", tools: TOOLS }],
      },
    ],
    steps: [
      { op: "reached", session: "s1", note: "not reached yet" },
      { op: "http", session: "s1", auth: "none", method: "POST", body: json(INIT), note: "no token" },
      { op: "http", session: "s1", auth: "wrong", method: "POST", body: json(INIT), note: "a wrong token" },
      { op: "reached", session: "s1", note: "a refused request does not reach it" },
      { op: "http", session: "s1", method: "GET", headers: { accept: "text/event-stream" }, note: "GET" },
      { op: "reached", session: "s1", note: "an authorized request reaches it" },
      post("s1", INIT, "initialize"),
      post("s1", { jsonrpc: "2.0", method: "notifications/initialized" }, "initialized"),
      post("s1", rpc(2, "ping"), "ping", { headers: { "mcp-protocol-version": "2025-06-18" } }),
      { op: "listedWithin", session: "s1", args: [0, 10_000_000_000_000], note: "not listed yet" },
      post("s1", rpc(3, "tools/list"), "list", { headers: { "mcp-protocol-version": "2025-06-18" } }),
      { op: "listedWithin", session: "s1", args: [0, 10_000_000_000_000], note: "listed" },
      post("s1", rpc(4, "tools/call", { name: "echo", arguments: { text: "hi" } }), "echo"),
      post("s1", rpc(5, "tools/call", { name: "echo" }), "echo without arguments"),
      post("s1", rpc(6, "tools/call", { name: "picture", arguments: {} }), "images"),
      post("s1", rpc(7, "tools/call", { name: "refuse", arguments: {} }), "a failed tool"),
      post("s1", rpc(8, "tools/call", { name: "explode", arguments: {} }), "a broken tool"),
      post("s1", rpc(9, "tools/call", { name: "missing", arguments: {} }), "an unknown tool"),
      post(
        "s1",
        rpc(10, "tools/call", { name: "echo", arguments: {}, _meta: { progressToken: "p1" } }),
        "with a progress token",
      ),
      post("s1", rpc(11, "nope/nothing"), "an unknown method"),
      post("s1", [rpc(12, "ping"), rpc(13, "tools/list")], "a batch"),
      post("s1", rpc(14, "ping"), "an unsupported protocol version", {
        headers: { "mcp-protocol-version": "1999-01-01" },
      }),
      {
        ...post("s1", rpc(15, "ping"), "no event-stream accept"),
        headers: { accept: "application/json", "content-type": "application/json" },
      },
      { ...post("s1", rpc(16, "ping"), "a text body"), headers: { accept: ACCEPT, "content-type": "text/plain" } },
      post("s1", "{ not json", "invalid JSON"),
      post("s1", json({ hello: "world" }), "not JSON-RPC"),
      post("s1", "", "an empty body"),
      { op: "setThreadId", session: "s1", args: ["thread-1b"], note: "the thread id changes" },
      post("s1", rpc(17, "tools/call", { name: "echo", arguments: { after: "rename" } }), "a call after the rename"),
      { op: "close", session: "s1", note: "close" },
      post("s1", rpc(18, "ping"), "after close"),
    ],
  },
  {
    name: "a dropped route gets a new token",
    sessions: [{ name: "s1", thread: "thread-1", turn: null, namespaces: [{ name: "codebot", tools: TOOLS }] }],
    steps: [
      { op: "dropped", session: "s1", args: [0, 1000], note: "never listed, long ago: dropped" },
      { op: "renew", session: "s1", note: "renew" },
      post("s1", rpc(1, "tools/list"), "the new token lists"),
      post("s1", rpc(2, "tools/list"), "the old token still answers", { auth: "first" }),
      { op: "dropped", session: "s1", args: ["now", 1000], note: "listed after the renewal: not dropped" },
      post("s1", rpc(3, "tools/call", { name: "echo", arguments: {} }), "no active turn: a new turn id"),
    ],
  },
  {
    name: "a shared folder",
    sessions: [
      {
        name: "s1",
        thread: "thread-1",
        turn: "turn-1",
        namespaces: [{ name: "codebot", tools: TOOLS }],
        directory: "/work/project",
      },
      {
        name: "s2",
        thread: "thread-2",
        turn: "turn-2",
        namespaces: [{ name: "codebot", tools: OTHER_TOOLS }],
        directory: "/work/project",
      },
      {
        name: "s3",
        thread: "thread-3",
        turn: null,
        namespaces: [{ name: "codebot", tools: TOOLS }],
        directory: "/work/other",
      },
    ],
    steps: [
      post("s1", rpc(1, "tools/list"), "both members' tools"),
      post("s2", rpc(2, "tools/list"), "the same route"),
      post("s1", rpc(3, "tools/call", { name: "echo", arguments: {} }), "two members in a turn: no session named"),
      post(
        "s1",
        rpc(4, "tools/call", { name: "other", arguments: {}, _meta: { "ai.opencode/sessionID": "thread-2" } }),
        "named session",
      ),
      post(
        "s1",
        rpc(5, "tools/call", { name: "echo", arguments: {}, _meta: { "ai.opencode/sessionID": "thread-9" } }),
        "a subagent's session",
      ),
      post("s3", rpc(6, "tools/call", { name: "echo", arguments: {} }), "another folder"),
      { op: "close", session: "s2", note: "s2 closes" },
      post("s1", rpc(7, "tools/list"), "only s1's tools"),
      post("s1", rpc(8, "tools/call", { name: "echo", arguments: {} }), "one member in a turn"),
    ],
  },
];

const results: any[] = [];
for (const scenario of scenarios) results.push(await runScenario(scenario));
writeFileSync(join(out, "mcp-bridge.json"), `${JSON.stringify({ scenarios: results }, null, 1)}\n`);
console.log(`wrote ${results.length} scenarios, ${results.reduce((n, s) => n + s.steps.length, 0)} steps`);
process.exit(0);

async function runScenario(scenario: Scenario) {
  const bridge = new LocalMcpBridge();
  const calls: any[] = [];
  const sessions: Record<string, any> = {};
  const firstServers: Record<string, any> = {};
  const turns: Record<string, string | null> = {};
  for (const spec of scenario.sessions) {
    turns[spec.name] = spec.turn;
    const session = await runCauseEffect(
      bridge.createSession(
        spec.thread,
        spec.namespaces.map((namespace) => ({ type: "namespace", ...namespace })),
        () => turns[spec.name],
        (call: any, _signal: AbortSignal, detachAfterMs: number | undefined, subagent: boolean) => {
          calls.push({ ...call, detachAfterMs: detachAfterMs ?? null, subagent });
          return answer(call.tool, call.arguments);
        },
        spec.directory,
      ),
    );
    sessions[spec.name] = session;
    firstServers[spec.name] = structuredClone(session.servers);
  }
  const tokens: string[] = [];
  const urls = new Set<string>();
  const normalize = (value: any): any => {
    let text = JSON.stringify(value ?? null);
    text = text.replace(/http:\/\/127\.0\.0\.1:\d+\//g, "http://127.0.0.1:<port>/");
    text = text.replace(/Bearer ([A-Za-z0-9_-]{43})/g, (_, token) => {
      if (!tokens.includes(token)) tokens.push(token);
      return `Bearer <token:${tokens.indexOf(token) + 1}>`;
    });
    text = text.replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>");
    return JSON.parse(text);
  };
  const created = normalize(
    scenario.sessions.map((spec) => ({ session: spec.name, servers: sessions[spec.name].servers })),
  );
  for (const spec of scenario.sessions) for (const server of sessions[spec.name].servers) urls.add(server.url);
  const steps: any[] = [];
  for (const step of scenario.steps) {
    calls.length = 0;
    const session = sessions[step.session];
    let outcome: any;
    if (step.op === "http") {
      const server = (step.auth === "first" ? firstServers[step.session] : session.servers)[0];
      const headers: Record<string, string> = { ...(step.headers ?? {}) };
      if (step.auth === undefined || step.auth === "token" || step.auth === "first")
        headers.authorization = server.headers[0].value;
      if (step.auth === "wrong") headers.authorization = `Bearer ${"x".repeat(43)}`;
      const response = await fetch(server.url, {
        method: step.method ?? "POST",
        headers,
        ...(step.body === undefined || step.method === "GET" ? {} : { body: step.body }),
      });
      const contentType = response.headers.get("content-type");
      const text = await response.text();
      let body: any = text;
      if (contentType?.startsWith("text/event-stream")) {
        body = text
          .split("\n\n")
          .filter((chunk) => chunk.trim().length > 0)
          .map((chunk) => {
            const lines = chunk.split("\n");
            const event = lines.find((line) => line.startsWith("event: "))?.slice(7) ?? null;
            const data = lines
              .filter((line) => line.startsWith("data: "))
              .map((line) => line.slice(6))
              .join("\n");
            return { event, data: data ? JSON.parse(data) : null };
          });
      } else if (contentType?.includes("json") && text) {
        body = JSON.parse(text);
      }
      outcome = { status: response.status, contentType, allow: response.headers.get("allow"), answer: body };
    } else {
      const args = (step.args ?? []).map((arg) => (arg === "now" ? Date.now() - 1 : arg));
      const result = (session as any)[step.op](...args);
      outcome = { result: result === undefined ? null : structuredClone(result) };
    }
    steps.push(normalize({ ...step, ...outcome, calls: structuredClone(calls) }));
  }
  await runCauseEffect(bridge.close());
  return { name: scenario.name, sessions: scenario.sessions, created, steps };
}
