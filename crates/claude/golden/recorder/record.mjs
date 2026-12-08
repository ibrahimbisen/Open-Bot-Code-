// Records the wire traffic of the TS SDK (the same library claude-client.ts uses) for the WP4 scenarios.
// usage: node record.mjs <scenario|all> <outDir>
// Both directions are teed at the process boundary: {"d":"in"|"out"|"args","l":<line>}.
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, writeFileSync, appendFileSync, rmSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createRequire } from "node:module";
const root = process.env.CODEBOT_ROOT;
const require = createRequire(join(root, "package.json"));
const sdk = await import(require.resolve("@anthropic-ai/claude-agent-sdk"));
const { z } = require("zod");
const { query, tool, createSdkMcpServer, listSessions } = sdk;

const CLAUDE = process.env.CLAUDE_BIN ?? "claude";
const MODEL = "haiku";
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg==";
const [scenario, outDir] = process.argv.slice(2);
mkdirSync(outDir, { recursive: true });

function makeWork(name) {
  const dir = join(tmpdir(), "wp4-work", name);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, "hello.txt"), "kiwi-42\n");
  return dir;
}

function tee(file) {
  return (o) => {
    appendFileSync(file, JSON.stringify({ d: "args", l: JSON.stringify(o.args) }) + "\n");
    const child = spawn(CLAUDE, o.args, { cwd: o.cwd, env: o.env, stdio: ["pipe", "pipe", "pipe"], signal: o.signal });
    child.stderr.on("data", () => {});
    const origWrite = child.stdin.write.bind(child.stdin);
    child.stdin.write = (chunk, ...rest) => {
      for (const l of String(chunk).split("\n").filter(Boolean)) appendFileSync(file, JSON.stringify({ d: "in", l }) + "\n");
      return origWrite(chunk, ...rest);
    };
    let buf = "";
    child.stdout.on("data", (c) => {
      buf += c.toString("utf8");
      let i;
      while ((i = buf.indexOf("\n")) >= 0) {
        const l = buf.slice(0, i); buf = buf.slice(i + 1);
        if (l) appendFileSync(file, JSON.stringify({ d: "out", l }) + "\n");
      }
    });
    return child;
  };
}

function userMsg(content, sessionId = "") {
  return { type: "user", message: { role: "user", content }, parent_tool_use_id: null, session_id: sessionId };
}

async function run(name, { prompts, options = {}, onMessage }) {
  const cwd = makeWork(name);
  const file = join(outDir, `${name}.jsonl`);
  rmSync(file, { force: true });
  const sessionId = crypto.randomUUID();
  let closeInput; const closed = new Promise((r) => { closeInput = r; });
  const q = query({
    prompt: (async function* () { for (const p of prompts) yield p; await closed; })(),
    options: {
      cwd, model: MODEL, settingSources: [], strictMcpConfig: true, permissionMode: "default",
      includePartialMessages: true, persistSession: true, sessionId,
      spawnClaudeCodeProcess: tee(file), maxTurns: 6, ...options(cwd),
    },
  });
  let results = 0;
  for await (const m of q) {
    if (m.type === "result") results++;
    const stop = await onMessage?.(m, q);
    if (m.type === "result" && results >= prompts.length) break;
    if (stop === "stop") break;
  }
  closeInput(); q.close();
  return { cwd, sessionId };
}

// the prompt generator must stay open until the result arrives; wrap prompts so the stream ends after results.
async function* gen(list, gate) { for (const p of list) { await gate(); yield p; } }

// Two-turn scenario: after the first result `between(q)` runs, then the second prompt is sent.
async function runTwo(name, { first, second, options = () => ({}), between }) {
  const cwd = makeWork(name);
  const file = join(outDir, `${name}.jsonl`);
  rmSync(file, { force: true });
  let go; const gate = new Promise((r) => { go = r; });
  let closeInput; const closed = new Promise((r) => { closeInput = r; });
  const q = query({
    prompt: (async function* () { yield first; await gate; yield second; await closed; })(),
    options: { cwd, model: MODEL, settingSources: [], strictMcpConfig: true, permissionMode: "default", includePartialMessages: true,
      persistSession: true, sessionId: crypto.randomUUID(), spawnClaudeCodeProcess: tee(file), maxTurns: 6, ...options(cwd) },
  });
  let results = 0;
  for await (const m of q) {
    if (m.type !== "result") continue;
    results++;
    if (results === 1) { await between?.(q); go(); }
    else break;
  }
  closeInput(); q.close();
}

const scenarios = {
  async set_model() {
    await runTwo("set_model", { first: userMsg("Reply with exactly: one"), second: userMsg("Reply with exactly: two"),
      options: () => ({ tools: [] }), between: (q) => q.setModel("haiku") });
  },
  async set_permission_mode() {
    await runTwo("set_permission_mode", { first: userMsg("Reply with exactly: one"),
      second: userMsg("Use the Write tool to create out.txt in the current directory containing the word hi, then reply: done."),
      options: () => ({ tools: ["Write"], canUseTool: async (n, i) => ({ behavior: "allow", updatedInput: i }) }),
      between: (q) => q.setPermissionMode("acceptEdits") });
  },
  async compaction() {
    await runTwo("compaction", { first: userMsg("Remember the secret word: kiwi. Reply with: ok"), second: userMsg("/compact"),
      options: () => ({ tools: [] }) });
  },
  async elicitation() {
    const server = join(import.meta.dirname, "elicit-server.mjs");
    await run("elicitation", { prompts: [userMsg("Call the ask tool of the elicit MCP server, then reply with the answer it returns.")],
      options: () => ({ tools: [], mcpServers: { elicit: { type: "stdio", command: "node", args: [server] } },
        canUseTool: async (n, i) => ({ behavior: "allow", updatedInput: i }),
        onElicitation: async () => ({ action: "accept", content: { answer: "mango" } }) }) });
  },
  async plain() { await run("plain", { prompts: [userMsg("Reply with exactly: pong")], options: () => ({ tools: [] }) }); },
  async tool_allow() {
    await run("tool_allow", { prompts: [userMsg("Use the Write tool to create out.txt in the current directory containing the word hi, then reply: done.")],
      options: () => ({ tools: ["Write"], canUseTool: async (n, i) => ({ behavior: "allow", updatedInput: i }) }) });
  },
  async tool_deny() {
    await run("tool_deny", { prompts: [userMsg("Use the Write tool to create out.txt in the current directory containing the word hi. If denied, reply: denied.")],
      options: () => ({ tools: ["Write"], canUseTool: async () => ({ behavior: "deny", message: "Denied by probe." }) }) });
  },
  async hook_block() {
    await run("hook_block", { prompts: [userMsg("Use the Read tool to read hello.txt in the current directory. If blocked, reply: blocked.")],
      options: () => ({ tools: ["Read"], canUseTool: async (n, i) => ({ behavior: "allow", updatedInput: i }),
        hooks: { PreToolUse: [{ hooks: [async () => ({ decision: "block", reason: "Blocked by probe hook." })] }] } }) });
  },
  async interrupt() {
    let interrupted = false;
    await run("interrupt", { prompts: [userMsg('Run exactly this Bash command: node -e "setTimeout(()=>{},30000)" and then reply done.')],
      options: () => ({ tools: ["Bash"], canUseTool: async (n, i) => { setTimeout(() => {}, 0); return { behavior: "allow", updatedInput: i }; } }),
      onMessage: async (m, q) => {
        if (!interrupted && m.type === "assistant" && JSON.stringify(m.message.content).includes('"tool_use"')) {
          interrupted = true; await new Promise((r) => setTimeout(r, 1500)); await q.interrupt();
        }
        if (m.type === "result") return "stop";
      } });
  },
  async resume() {
    const first = await run("resume", { prompts: [userMsg("Remember the secret word: kiwi. Reply with: ok")], options: () => ({ tools: [] }) });
    const file = join(outDir, "resume.jsonl");
    const cwd = first.cwd;
    const q = query({ prompt: (async function* () { yield userMsg("What was the secret word? Reply with the word only."); })(),
      options: { cwd, model: MODEL, settingSources: [], strictMcpConfig: true, permissionMode: "default", includePartialMessages: true,
        resume: first.sessionId, tools: [], spawnClaudeCodeProcess: tee(file), maxTurns: 3 } });
    for await (const m of q) if (m.type === "result") break;
    q.close();
  },
  async image() {
    await run("image", { prompts: [userMsg([{ type: "image", source: { type: "base64", media_type: "image/png", data: PNG } }, { type: "text", text: "What single color is this 1x1 image? One word." }])],
      options: () => ({ tools: [] }) });
  },
  async mcp() {
    const server = createSdkMcpServer({ name: "probe", version: "1.0.0", tools: [
      tool("add", "Add two integers", { a: z.number(), b: z.number() }, async ({ a, b }) => ({ content: [{ type: "text", text: String(a + b) }] })) ] });
    await run("mcp", { prompts: [userMsg("Call the add tool of the probe MCP server with a=2 and b=3, then reply with the sum only.")],
      options: () => ({ tools: [], mcpServers: { probe: server }, canUseTool: async (n, i) => ({ behavior: "allow", updatedInput: i }) }) });
  },
  async usage() {
    await run("usage", { prompts: [userMsg("Reply with exactly: ok")], options: () => ({ tools: [] }),
      onMessage: async (m, q) => { if (m.type === "result") await q.getContextUsage().catch(() => null); } });
  },
  async session_list() {
    const cwd = require("node:fs").realpathSync(join(tmpdir(), "wp4-work", "plain"));
    const sessions = await listSessions({ dir: cwd });
    writeFileSync(join(outDir, "session_list.json"), JSON.stringify(sessions.map((s) => ({ ...s, lastModified: 0 })), null, 1));
  },
};
const names = scenario === "all" ? Object.keys(scenarios) : [scenario];
for (const n of names) { console.log("scenario", n); await scenarios[n](); }
process.exit(0);
