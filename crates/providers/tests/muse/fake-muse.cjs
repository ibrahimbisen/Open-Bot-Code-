#!/usr/bin/env node
// Test support: a scripted `muse serve` (MSP over stdio, no network). FAKE_MUSE_SCRIPT is a JSON file
// { rules: [...] }; FAKE_MUSE_LOG is a folder where each process writes proc-<n>.jsonl (its start, every line in and out).
const fs = require("node:fs");
const path = require("node:path");

const script = JSON.parse(fs.readFileSync(process.env.FAKE_MUSE_SCRIPT, "utf8"));
const logDir = process.env.FAKE_MUSE_LOG;
let index = 1;
for (; ; index += 1) {
  try {
    fs.writeFileSync(path.join(logDir, `proc-${index}.jsonl`), "", { flag: "wx" });
    break;
  } catch {}
}
const logFile = path.join(logDir, `proc-${index}.jsonl`);
const log = (record) => fs.appendFileSync(logFile, `${JSON.stringify(record)}\n`);
const ENV_SEEN = ["MUSE_NO_AUTO_UPDATE", "META_API_KEY", "meta_api_key", "Meta_Api_Key", "MUSE_TEST_AGENT_ENV"];
log({
  start: {
    args: process.argv.slice(2),
    env: Object.fromEntries(ENV_SEEN.filter((name) => name in process.env).map((name) => [name, process.env[name]])),
  },
});

const rules = (script.rules ?? []).map((rule) => ({ ...rule, used: 0 }));
const vars = {};
let nextServerId = 1;

function lookup(root, dotted) {
  let value = root;
  for (const part of dotted.split(".")) {
    if (value === null || value === undefined) return undefined;
    value = value[part];
  }
  return value;
}

function fill(value, params) {
  if (typeof value === "string") {
    if (value === "$proc") return index;
    if (value.startsWith("$p.")) return lookup(params, value.slice(3));
    if (value.startsWith("$v.")) return lookup(vars, value.slice(3));
    return value.replace(/\$\{([pv])\.([^}]+)\}/gu, (_, root, dotted) =>
      String(lookup(root === "p" ? params : vars, dotted)),
    );
  }
  if (Array.isArray(value)) return value.map((entry) => fill(entry, params));
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([key, entry]) => [key, fill(entry, params)]));
  return value;
}

function send(message) {
  log({ out: message });
  process.stdout.write(`${JSON.stringify(message)}\n`);
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function matches(rule, message) {
  if (rule.method !== message.method) return false;
  if (rule.proc !== undefined && rule.proc !== index) return false;
  if (rule.times !== undefined && rule.used >= rule.times) return false;
  if (rule.when) {
    for (const [dotted, expected] of Object.entries(rule.when))
      if (JSON.stringify(lookup(message.params, dotted)) !== JSON.stringify(expected)) return false;
  }
  return true;
}

async function handle(message) {
  const isRequest = message.id !== undefined && typeof message.method === "string";
  if (typeof message.method !== "string") return;
  const rule = rules.find((candidate) => matches(candidate, message));
  if (!rule) {
    if (isRequest)
      send({
        jsonrpc: "2.0",
        id: message.id,
        error: { code: -32601, message: `fake: no rule for ${message.method}`, data: { kind: "methodNotFound" } },
      });
    return;
  }
  rule.used += 1;
  const params = message.params ?? {};
  for (const [name, source] of Object.entries(rule.save ?? {})) vars[name] = fill(source, params);
  if (rule.stderr) process.stderr.write(fill(rule.stderr, params));
  if (rule.delayMs) await sleep(rule.delayMs);
  if (isRequest && !rule.noReply) {
    if (rule.raw !== undefined) {
      log({ outRaw: rule.raw });
      process.stdout.write(`${fill(rule.raw, params)}\n`);
    } else if (rule.error) send({ jsonrpc: "2.0", id: message.id, error: fill(rule.error, params) });
    else send({ jsonrpc: "2.0", id: message.id, result: fill(rule.result ?? {}, params) });
  }
  for (const step of rule.then ?? []) {
    if (step.delayMs) await sleep(step.delayMs);
    if (step.stderr) process.stderr.write(fill(step.stderr, params));
    if (step.notify) send({ jsonrpc: "2.0", method: step.notify, params: fill(step.params ?? {}, params) });
    if (step.request) {
      const id = nextServerId;
      nextServerId += 1;
      send({ jsonrpc: "2.0", id, method: step.request, params: fill(step.params ?? {}, params) });
    }
    if (step.raw !== undefined) {
      log({ outRaw: step.raw });
      process.stdout.write(`${fill(step.raw, params)}\n`);
    }
    if (step.exit !== undefined) {
      log({ exit: step.exit });
      process.exit(step.exit);
    }
  }
}

let buffer = "";
let queue = Promise.resolve();
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buffer += chunk;
  for (let newline = buffer.indexOf("\n"); newline >= 0; newline = buffer.indexOf("\n")) {
    const line = buffer.slice(0, newline);
    buffer = buffer.slice(newline + 1);
    if (!line.trim()) continue;
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      log({ inRaw: line });
      continue;
    }
    log({ in: message });
    queue = queue.then(() => handle(message));
  }
});
process.stdin.on("end", () => {
  queue.then(() => {
    log({ eof: true });
    process.exit(script.exitCodeOnEof ?? 0);
  });
});
