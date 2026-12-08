#!/usr/bin/env node
// Test support: an ACP agent for sign-in tests. AUTH_SCRIPT (env) is a JSON file:
// { responses: { "<method>": <response> | [<response per call>] }, silent: ["<method>"], exitAfter: "<method>",
//   firstRequest: true, openOn: { method, url } }, a response is { result } or { error }.
// Every line in and out is appended to AUTH_LOG as {dir:"c2a"|"a2c", msg}.
const fs = require("node:fs");
const { spawn } = require("node:child_process");
const script = JSON.parse(fs.readFileSync(process.env.AUTH_SCRIPT, "utf8"));
const log = (dir, msg) => fs.appendFileSync(process.env.AUTH_LOG, `${JSON.stringify({ dir, msg })}\n`);
const write = (msg) => {
  log("a2c", msg);
  process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...msg })}\n`);
};
const calls = {};
if (script.firstRequest) write({ id: 900, method: "fs/read_text_file", params: {} });
function handle(message) {
  log("c2a", message);
  const { id, method } = message;
  if (method === undefined) return;
  if (script.openOn && script.openOn.method === method) spawn("open", [script.openOn.url], { stdio: "ignore" });
  if ((script.silent || []).includes(method)) return;
  let response = (script.responses || {})[method];
  if (Array.isArray(response)) {
    calls[method] = (calls[method] || 0) + 1;
    response = response[Math.min(calls[method], response.length) - 1];
  }
  const delay = script.openOn && script.openOn.method === method ? script.delayMs || 0 : 0;
  setTimeout(() => write({ id, ...(response || { result: {} }) }), delay);
  if (script.exitAfter === method) setTimeout(() => process.exit(0), 30);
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
process.stdin.on("end", () => process.exit(0));
setInterval(() => {}, 1000);
