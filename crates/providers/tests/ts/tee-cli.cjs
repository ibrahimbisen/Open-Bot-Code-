#!/usr/bin/env node
// Test support: runs TEE_TARGET (a script) with the same arguments and records every JSON line
// between the client and the target to TEE_OUT, in arrival order: {"dir":"out"|"in","msg":...}.
// "out" = client to server. A request with method "debug/crash" makes this process write a panic
// line to stderr and exit with code 101 (a CLI crash).
const { spawn } = require("node:child_process");
const fs = require("node:fs");
const target = process.env.TEE_TARGET;
const out = process.env.TEE_OUT;
if (process.argv.includes("--version") && !process.env.TEE_COMMAND) {
  process.stdout.write("codex-cli 0.160.1\n");
  process.exit(0);
}
// TEE_COMMAND (JSON array) replaces "node TEE_TARGET"; TEE_CRASH_METHOD crashes on that method too.
const command = process.env.TEE_COMMAND ? JSON.parse(process.env.TEE_COMMAND) : [process.execPath, target];
const crashMethod = process.env.TEE_CRASH_METHOD || "debug/crash";
const child = spawn(command[0], [...command.slice(1), ...process.argv.slice(2)], { stdio: ["pipe", "pipe", "inherit"] });
const record = (dir, line) => {
  let msg;
  try {
    msg = JSON.parse(line);
  } catch {
    return;
  }
  fs.appendFileSync(out, `${JSON.stringify({ dir, msg })}\n`);
  return msg;
};
const lines = (stream, handle) => {
  let buffer = "";
  stream.on("data", (chunk) => {
    buffer += chunk.toString("utf8");
    for (;;) {
      const at = buffer.indexOf("\n");
      if (at < 0) return;
      const line = buffer.slice(0, at);
      buffer = buffer.slice(at + 1);
      if (line.trim()) handle(line);
    }
  });
};
lines(process.stdin, (line) => {
  const msg = record("out", line);
  if (msg && msg.method === crashMethod) {
    process.stderr.write("thread 'main' panicked at src/server.rs:10:5: simulated crash\n");
    process.exit(101);
  }
  child.stdin.write(`${line}\n`);
});
lines(child.stdout, (line) => {
  record("in", line);
  process.stdout.write(`${line}\n`);
});
process.stdin.on("end", () => child.stdin.end());
child.on("exit", (code) => process.exit(code ?? 0));
