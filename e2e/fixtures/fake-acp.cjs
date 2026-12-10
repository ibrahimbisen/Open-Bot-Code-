#!/usr/bin/env node
"use strict";
const fs = require("node:fs");

const VERSION = "1.52.0";
const MODEL = "e2e-model";
const LOG = process.env.CODEBOT_E2E_ACP_LOG;
const LABEL = process.env.CODEBOT_E2E_ACP_LABEL || "acp";
const args = process.argv.slice(2);
const log = (entry) => {
  if (!LOG) return;
  fs.appendFileSync(LOG, `${JSON.stringify({ label: LABEL, ...entry, pid: process.pid, at: Date.now() })}\n`);
};
const write = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
process.stdout.on("error", (error) => {
  if (error.code === "EPIPE") process.exit(0);
  throw error;
});

if (args.includes("--version") || args.includes("-V")) {
  process.stdout.write(`kimi, version ${VERSION}\n`);
  process.exit(0);
}

if (args.length > 0 && args[0] !== "acp") {
  log({ command: args.join(" ").slice(0, 200) });
  if (args.includes("--help")) process.stdout.write("Usage: kimi login [OPTIONS]\n");
  process.exit(0);
}

log({ launch: true, args, cwd: process.cwd(), ppid: process.ppid });

const models = () => ({
  availableModels: [{ modelId: MODEL, name: "E2E Model", description: "E2E fake model" }],
  currentModelId: MODEL,
});

let sessionCount = 0;
const prompts = new Map();
const sessionMcp = new Map();
const mcpCount = (params) => (Array.isArray(params.mcpServers) ? params.mcpServers.length : 0);

function promptText(params) {
  return (Array.isArray(params.prompt) ? params.prompt : [])
    .filter((block) => block && block.type === "text" && typeof block.text === "string")
    .map((block) => block.text)
    .join("\n");
}

function say(sessionId, text) {
  write({
    method: "session/update",
    params: { sessionId, update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text } } },
  });
}

const handlers = {
  initialize: () => ({
    protocolVersion: 1,
    agentCapabilities: {
      loadSession: true,
      promptCapabilities: { image: false, audio: false, embeddedContext: true },
      mcpCapabilities: { http: true, sse: false },
    },
    agentInfo: { name: `e2e-${LABEL}`, title: `E2E ${LABEL}`, version: VERSION },
    authMethods: [],
  }),
  authenticate: () => ({}),
  "session/new": (params) => {
    sessionCount += 1;
    const sessionId = `e2e-${LABEL}-${process.pid}-${sessionCount}`;
    sessionMcp.set(sessionId, mcpCount(params));
    return { sessionId, models: models() };
  },
  "session/load": (params) => {
    sessionMcp.set(params.sessionId, mcpCount(params));
    return { models: models() };
  },
  "session/resume": (params) => {
    sessionMcp.set(params.sessionId, mcpCount(params));
    return { models: models() };
  },
  "session/set_model": () => ({}),
  "session/set_mode": () => ({}),
  "session/set_config_option": () => ({ configOptions: [] }),
  "session/close": () => ({}),
  "session/list": () => ({ sessions: [] }),
  "session/prompt": (params) => {
    const sessionId = params.sessionId;
    const count = (prompts.get(sessionId) ?? 0) + 1;
    prompts.set(sessionId, count);
    const text = promptText(params);
    const words = text
      .replace(/\[[^\]]*\]/gu, "")
      .trim()
      .split(/\s+/u)
      .filter(Boolean)
      .slice(-4)
      .join(" ");
    const reply = `E2E ${LABEL} reply: ${words} [done s=${String(sessionId).slice(-12)} n=${count}]`;
    for (const piece of reply.match(/\S+\s*/gu) ?? [reply]) say(sessionId, piece);
    log({
      prompted: sessionId,
      n: count,
      mcpAtPrompt: sessionMcp.has(sessionId) ? sessionMcp.get(sessionId) : null,
      prompt: text.slice(0, 120),
      promptTail: text.slice(-120),
    });
    return { stopReason: "end_turn" };
  },
};

function answer(message) {
  const params = message.params ?? {};
  log({
    method: message.method,
    client: message.method === "initialize" ? Object.keys(params).sort().join(",") : null,
    sessionId: typeof params.sessionId === "string" ? params.sessionId : null,
    modelId: typeof params.modelId === "string" ? params.modelId : null,
    cwd: typeof params.cwd === "string" ? params.cwd : null,
    mcpServers: Array.isArray(params.mcpServers) ? params.mcpServers.length : null,
  });
  const handler = handlers[message.method];
  if (!handler)
    return write({ id: message.id, error: { code: -32601, message: `Method not found: ${message.method}` } });
  write({ id: message.id, result: handler(params) });
}

let buffer = "";
process.stdin.on("data", (chunk) => {
  buffer += chunk.toString("utf8");
  for (;;) {
    const newline = buffer.indexOf("\n");
    if (newline < 0) break;
    const line = buffer.slice(0, newline).trim();
    buffer = buffer.slice(newline + 1);
    if (!line) continue;
    const message = JSON.parse(line);
    if (typeof message.method !== "string") continue;
    if (message.id === undefined || message.id === null) log({ notification: message.method });
    else answer(message);
  }
});
process.stdin.on("end", () => {
  log({ stdinClosed: true });
  process.exit(0);
});
