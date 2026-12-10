#!/usr/bin/env node
// Test support (AGENT-PROV, `tests/provider_switch.rs`): a small ACP agent on stdio (newline JSON-RPC) that stands
// in for a provider CLI such as `kimi acp`. It lists the models of FAKE_MODELS (comma separated, default
// "kimi-k3,kimi-k3-turbo"), opens sessions, answers a prompt with one text chunk, and writes each request method to
// FAKE_LOG (one line each) when that is set. No network, no files besides FAKE_LOG.
const fs = require("node:fs");
const readline = require("node:readline");

const log = process.env.FAKE_LOG;
const models = (process.env.FAKE_MODELS || "kimi-k3,kimi-k3-turbo").split(",").filter(Boolean);
const write = (value) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...value })}\n`);
const listed = () => ({
  availableModels: models.map((modelId) => ({ modelId, name: modelId.toUpperCase() })),
  currentModelId: models[0],
});
let sessions = 0;

function answer(request) {
  const params = request.params || {};
  switch (request.method) {
    case "initialize":
      return {
        protocolVersion: 1,
        agentInfo: { name: "fake-acp", version: "9.9.9" },
        agentCapabilities: { loadSession: true, promptCapabilities: { image: false } },
        authMethods: [],
      };
    case "session/new":
      sessions += 1;
      return { sessionId: `fake-session-${sessions}`, models: listed() };
    case "session/load":
    case "session/resume":
      return { models: listed() };
    case "session/prompt":
      write({
        method: "session/update",
        params: {
          sessionId: params.sessionId,
          update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "Done." } },
        },
      });
      return { stopReason: "end_turn" };
    case "session/list":
      return { sessions: [] };
    default:
      return {};
  }
}

readline.createInterface({ input: process.stdin }).on("line", (line) => {
  let message;
  try {
    message = JSON.parse(line);
  } catch {
    return;
  }
  if (typeof message.method !== "string") return;
  if (log) fs.appendFileSync(log, `${message.method}\n`);
  if (message.id === undefined || message.id === null) return;
  write({ id: message.id, result: answer(message) });
});
