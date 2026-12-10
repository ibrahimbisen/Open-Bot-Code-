#!/usr/bin/env node
// Test support: a configurable ACP agent for the discovery, resume, history and stall conformance
// recordings. AGENT_CONFIG (env) is a JSON file:
//   capabilities, newResult, optionsAfter { <model id>: configOptions }, history [updates replayed by session/load],
//   loadResult, missing (session ids that are not found), prompts { <text>: { updates, notifications ($session = the session id), after (updates), silent, result, error,
//   requests } }
//   (requests go out after the updates; the prompt answer waits for their answers)
const fs = require("node:fs");
const config = JSON.parse(fs.readFileSync(process.env.AGENT_CONFIG, "utf8"));
const write = (value) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...value })}\n`);
let sessions = 0;
let asked = 0;
const open = new Map();
const waiting = new Map();
const promptText = (params) =>
  (params.prompt || [])
    .map((block) => block.text || "")
    .join("")
    .trim();
function handle(message) {
  const { id, method, params = {} } = message;
  switch (method) {
    case "initialize":
      return write({
        id,
        result: {
          protocolVersion: 1,
          agentInfo: { name: "scripted", version: "0.0.0" },
          agentCapabilities: config.capabilities ?? { loadSession: true },
          authMethods: [],
        },
      });
    case "session/new": {
      sessions += 1;
      return write({ id, result: { sessionId: `s-${sessions}`, ...(config.newResult ?? {}) } });
    }
    case "session/set_config_option": {
      const options = (config.optionsAfter ?? {})[params.value];
      return write(
        options ? { id, result: { configOptions: options } } : { id, error: { code: -32602, message: "bad value" } },
      );
    }
    case "session/load":
    case "session/resume": {
      if ((config.missing ?? []).includes(params.sessionId))
        return write({
          id,
          error: {
            code: -32002,
            message: `Session ${params.sessionId} not found`,
            data: { sessionId: params.sessionId },
          },
        });
      if (method === "session/load")
        for (const update of config.history ?? [])
          write({ method: "session/update", params: { sessionId: params.sessionId, update } });
      return write({ id, result: config.loadResult ?? {} });
    }
    case "session/prompt": {
      const scenario = (config.prompts ?? {})[promptText(params)];
      if (!scenario) return write({ id, error: { code: -32602, message: "no scenario" } });
      for (const update of scenario.updates ?? [])
        write({ method: "session/update", params: { sessionId: params.sessionId, update } });
      if (scenario.silent) return open.set(params.sessionId, id);
      // Notifications and later updates go out 10 ms apart (as a live agent sends them), then the scenario goes on.
      const paced = [
        ...(scenario.notifications ?? []).map((note) => ({
          method: note.method,
          params: JSON.parse(JSON.stringify(note.params).replaceAll("$session", params.sessionId)),
        })),
        ...(scenario.after ?? []).map((update) => ({
          method: "session/update",
          params: { sessionId: params.sessionId, update },
        })),
      ];
      if (paced.length > 0) {
        const next = (index) => {
          if (index === paced.length) return finishPrompt(id, params, scenario);
          write(paced[index]);
          setTimeout(() => next(index + 1), 10);
        };
        return setTimeout(() => next(0), 10);
      }
      return finishPrompt(id, params, scenario);
    }
    default:
      if (id !== undefined) write({ id, result: {} });
  }
}

function finishPrompt(id, params, scenario) {
  if (scenario.error) return setTimeout(() => write({ id, error: scenario.error }), 20);
  const answer = () => setTimeout(() => write({ id, result: scenario.result ?? { stopReason: "end_turn" } }), 20);
  const requests = scenario.requests ?? [];
  if (requests.length === 0) return answer();
  let left = requests.length;
  for (const request of requests) {
    asked += 1;
    const requestId = `agent-${asked}`;
    waiting.set(requestId, () => {
      left -= 1;
      if (left === 0) answer();
    });
    write({ id: requestId, method: request.method, params: { sessionId: params.sessionId, ...request.params } });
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
    if (message.method === undefined) {
      const answered = waiting.get(message.id);
      waiting.delete(message.id);
      if (answered) answered();
    } else if (message.method === "session/cancel") {
      const id = open.get(message.params.sessionId);
      open.delete(message.params.sessionId);
      if (id !== undefined) write({ id, result: { stopReason: "cancelled" } });
    } else handle(message);
  }
});
setInterval(() => {}, 1000);
