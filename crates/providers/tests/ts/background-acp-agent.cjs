#!/usr/bin/env node
const fs = require("node:fs");
const config = JSON.parse(fs.readFileSync(process.env.AGENT_CONFIG, "utf8"));
const argv = process.argv.slice(2);
if (argv[0] === "sessions") {
  fs.appendFileSync(process.env.TEE_OUT, `${JSON.stringify({ dir: "run", msg: { argv } })}\n`);
  process.exit(config.discardExit ?? 0);
}
const write = (value) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...value })}\n`);
const sessions = [];
const hung = [];
const counts = {};
let loads = 0;
let asked = 0;
const prompted = {};
const firstText = (params) => ((params.prompt || []).find((block) => block.type === "text") || {}).text || "";
const pick = (list, index) => (list.length === 0 ? undefined : list[Math.min(index, list.length - 1)]);
const next = (name) => {
  counts[name] = (counts[name] ?? 0) + 1;
  return counts[name] - 1;
};
const answerHung = (stopReason) => {
  for (const id of hung.splice(0)) write({ id, result: { stopReason } });
};
const send = (sessionId, scenario) => {
  for (const update of scenario.updates ?? []) write({ method: "session/update", params: { sessionId, update } });
  for (const request of scenario.requests ?? []) {
    asked += 1;
    write({ id: `agent-${asked}`, method: request.method, params: { sessionId, ...request.params } });
  }
};
function handle(message) {
  const { id, method, params = {} } = message;
  if (method === undefined) return;
  const hungAnswer = (config.answerHungOn ?? {})[method];
  if (hungAnswer) answerHung(hungAnswer);
  switch (method) {
    case "initialize":
      return write({ id, result: { protocolVersion: 1, agentInfo: config.agentInfo ?? { name: "scripted", version: "0.0.0" }, agentCapabilities: config.capabilities ?? { loadSession: true }, authMethods: [] } });
    case "session/new": {
      const sessionId = `s-${sessions.length + 1}`;
      sessions.push({ sessionId, cwd: params.cwd ?? "" });
      return write({ id, result: { sessionId, ...(config.newResult ?? {}) } });
    }
    case "session/cancel": {
      const reaction = pick(config.onCancel ?? [], next("cancel"));
      const react = () => {
        if (reaction) send(params.sessionId, reaction);
        if (reaction?.answer) answerHung(reaction.answer);
      };
      if (reaction?.afterMs) return setTimeout(react, reaction.afterMs);
      return react();
    }
    case "session/prompt": {
      const text = firstText(params);
      const entry = (config.prompts ?? {})[text] ?? (config.prompts ?? {})["*"] ?? {};
      const steps = Array.isArray(entry) ? entry : [entry];
      const scenario = pick(steps, prompted[text] ?? 0) ?? {};
      prompted[text] = (prompted[text] ?? 0) + 1;
      send(params.sessionId, scenario);
      if (scenario.hang) return hung.push(id);
      return setTimeout(() => write(scenario.error ? { id, error: scenario.error } : { id, result: scenario.result ?? { stopReason: "end_turn" } }), scenario.delayMs ?? 20);
    }
    case "session/resume": {
      const error = pick(config.resumeErrors ?? [], next("resume")) ?? config.resumeError;
      return write(error ? { id, error } : { id, result: config.resumeResult ?? {} });
    }
    case "session/list": {
      const updatedAt = pick(config.updatedAt ?? [], loads) ?? null;
      return write({ id, result: { sessions: sessions.map((session) => ({ ...session, title: null, updatedAt })) } });
    }
    case "session/load": {
      loads += 1;
      const replay = pick(config.loads ?? [], loads - 1) ?? {};
      for (const update of replay.updates ?? []) write({ method: "session/update", params: { sessionId: params.sessionId, update } });
      return write(replay.error ? { id, error: replay.error } : { id, result: {} });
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
    handle(JSON.parse(line));
  }
});
setInterval(() => {}, 1000);
