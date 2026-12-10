#!/usr/bin/env node
// Test support: a scripted ACP agent for the settings, sign-in, slash command, image, bridge and steering
// recordings. AGENT_CONFIG (env) is a JSON file:
//   capabilities, initExtra (merged into the initialize result), authMethods,
//   logNew (file that gets the params of each session/new), newResult (session/new result), newErrors [error or null per session/new call], afterNew [updates sent after the new answer],
//   generic (set_config_option changes currentValue of the session's own options), noConfigMethod (set_config_option -> -32601),
//   setModelError (error for session/set_model), steerResult (answer of _session/steering),
//   prompts { <first text>: { updates, silent, result, error, late, permission { toolCall, options } } }, "*" is the default,
//   promptSeq [scenario per session/prompt in order; wins over prompts]; late = updates sent 60 ms after the answer, error = JSON-RPC error answer.
const fs = require("node:fs");
const config = JSON.parse(fs.readFileSync(process.env.AGENT_CONFIG, "utf8"));
const write = (value) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...value })}\n`);
let sessions = 0;
let newCalls = 0;
let promptCount = 0;
const open = new Map();
const options = new Map();
const waiting = new Map();
const firstText = (params) => ((params.prompt || []).find((block) => block.type === "text") || {}).text || "";
const text = (value) => ({ sessionUpdate: "agent_message_chunk", content: { type: "text", text: value } });
function handle(message) {
  const { id, method, params = {} } = message;
  switch (method) {
    case "initialize":
      return write({ id, result: { protocolVersion: 1, agentInfo: { name: "scripted", version: "0.0.0" }, agentCapabilities: config.capabilities ?? { loadSession: true }, authMethods: config.authMethods ?? [], ...(config.initExtra ?? {}) } });
    case "authenticate":
      return write({ id, result: {} });
    case "session/new": {
      if (config.logNew) fs.appendFileSync(config.logNew, `${JSON.stringify(params)}\n`);
      const error = (config.newErrors ?? [])[newCalls++];
      if (error) return write({ id, error });
      sessions += 1;
      const sessionId = `s-${sessions}`;
      const result = JSON.parse(JSON.stringify(config.newResult ?? {}));
      options.set(sessionId, result.configOptions ?? []);
      write({ id, result: { sessionId, ...result } });
      for (const update of config.afterNew ?? []) write({ method: "session/update", params: { sessionId, update } });
      return;
    }
    case "session/load":
      if (config.logLoad) fs.appendFileSync(config.logLoad, `${JSON.stringify(params)}\n`);
      for (const update of config.loadHistory ?? []) write({ method: "session/update", params: { sessionId: params.sessionId, update } });
      return write({ id, result: {} });
    case "session/set_model":
      return write(config.setModelError ? { id, error: config.setModelError } : { id, result: {} });
    case "session/set_config_option": {
      if (config.noConfigMethod) return write({ id, error: { code: -32601, message: "Method not found" } });
      const current = options.get(params.sessionId) ?? [];
      const target = current.find((entry) => entry.id === params.configId);
      if (!target) return write({ id, error: { code: -32602, message: "unknown option" } });
      target.currentValue = params.value;
      return write({ id, result: { configOptions: current } });
    }
    case "_session/steering":
      return write({ id, result: config.steerResult ?? {} });
    case "session/prompt": {
      const scenario = (config.promptSeq ?? [])[promptCount++] ?? (config.prompts ?? {})[firstText(params)] ?? (config.prompts ?? {})["*"] ?? {};
      for (const update of scenario.updates ?? []) write({ method: "session/update", params: { sessionId: params.sessionId, update } });
      const finish = () => {
        if (scenario.silent) return open.set(params.sessionId, id);
        write(scenario.error ? { id, error: scenario.error } : { id, result: scenario.result ?? { stopReason: "end_turn" } });
        if (scenario.late)
          setTimeout(() => {
            for (const update of scenario.late) write({ method: "session/update", params: { sessionId: params.sessionId, update } });
          }, 60);
      };
      if (scenario.permission) {
        const requestId = `perm-${id}`;
        waiting.set(requestId, (outcome) => {
          write({ method: "session/update", params: { sessionId: params.sessionId, update: text(`decision:${outcome.outcome === "selected" ? outcome.optionId : outcome.outcome}`) } });
          setTimeout(finish, 20);
        });
        return write({ id: requestId, method: "session/request_permission", params: { sessionId: params.sessionId, ...scenario.permission } });
      }
      return scenario.silent ? finish() : setTimeout(finish, 20);
    }
    default:
      if (id !== undefined) write({ id, result: {} });
  }
}
let buffer = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buffer += chunk;
  for (let at = buffer.indexOf("\n"); at >= 0; at = buffer.indexOf("\n")) {
    const line = buffer.slice(0, at).trim();
    buffer = buffer.slice(at + 1);
    if (!line) continue;
    const message = JSON.parse(line);
    if (message.method === "session/cancel") {
      const id = open.get(message.params.sessionId);
      open.delete(message.params.sessionId);
      if (id !== undefined) write({ id, result: { stopReason: "cancelled" } });
    } else if (message.method === undefined && waiting.has(message.id)) {
      const done = waiting.get(message.id);
      waiting.delete(message.id);
      done((message.result ?? {}).outcome ?? { outcome: "cancelled" });
    } else handle(message);
  }
});
setInterval(() => {}, 1000);
