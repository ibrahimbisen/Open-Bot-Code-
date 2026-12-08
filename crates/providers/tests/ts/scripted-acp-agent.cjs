#!/usr/bin/env node
// Test support: an ACP agent that answers `session/prompt` with a scripted list of `session/update`
// notifications. SCENARIOS (env) is a JSON file: { "<prompt text>": { updates: [...], result: {...}, error?: {...} } }.
const fs = require("node:fs");
const scenarios = JSON.parse(fs.readFileSync(process.env.SCENARIOS, "utf8"));
const write = (value) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...value })}\n`);
let sessions = 0;
const MODELS = { availableModels: [{ modelId: "fake/default", name: "Fake" }], currentModelId: "fake/default" };
const promptText = (params) =>
  (params.prompt || [])
    .map((block) => block.text || "")
    .join("")
    .replace(/^[\s\S]*<\/codebot-developer-instructions>/u, "")
    .trim();
let nextAsk = 1000;
const asks = new Map();
function ask(method, params) {
  const id = nextAsk++;
  return new Promise((resolve) => {
    asks.set(id, resolve);
    write({ id, method, params });
  });
}
async function runScenario(id, params, scenario) {
  for (const update of scenario.updates || []) {
    if (update.$ask) {
      const sent = JSON.parse(JSON.stringify(update.$ask.params).replaceAll("$session", params.sessionId));
      const reply = await ask(update.$ask.method, sent);
      write({ method: "session/update", params: { sessionId: params.sessionId, update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: `${update.$ask.name}: ${JSON.stringify(reply.error ?? reply.result)}\n` } } } });
    } else write({ method: "session/update", params: { sessionId: params.sessionId, update } });
  }
  setTimeout(() => write(scenario.error ? { id, error: scenario.error } : { id, result: scenario.result || { stopReason: "end_turn" } }), 20);
}
function handle(message) {
  const { id, method, params = {} } = message;
  if (method === undefined && id !== undefined && asks.has(id)) {
    asks.get(id)(message);
    asks.delete(id);
    return undefined;
  }
  if (method === "initialize")
    return write({ id, result: { protocolVersion: 1, agentInfo: { name: "scripted", version: "0.0.0" }, agentCapabilities: { loadSession: false }, authMethods: [] } });
  if (method === "session/new") {
    sessions += 1;
    return write({ id, result: { sessionId: `scripted-${sessions}`, models: MODELS } });
  }
  if (method === "session/prompt") {
    const scenario = scenarios[promptText(params)];
    if (!scenario) return write({ id, error: { code: -32602, message: "no scenario" } });
    void runScenario(id, params, scenario);
    return undefined;
  }
  if (id !== undefined) write({ id, result: {} });
  return undefined;
}
let buffer = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buffer += chunk;
  for (let at = buffer.indexOf("\n"); at >= 0; at = buffer.indexOf("\n")) {
    const line = buffer.slice(0, at).trim();
    buffer = buffer.slice(at + 1);
    if (line) handle(JSON.parse(line));
  }
});
setInterval(() => {}, 1000);
