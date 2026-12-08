// A small stand-in for codebot-core, used by client.test.ts. Behavior comes from argv[2].
//   normal | slow-ready | never-ready | ignore-shutdown | huge-line
import { createInterface } from "node:readline";

const mode = process.argv[2] ?? "normal";
const send = (value) => process.stdout.write(`${JSON.stringify(value)}\n`);
const ready = () => send({ event: "$/ready", payload: { protocol: 1 } });
if (mode === "normal" || mode === "ignore-shutdown" || mode === "huge-line") ready();
if (mode === "slow-ready") setTimeout(ready, 300);
if (mode === "ignore-shutdown") process.on("SIGTERM", () => {});

const cancelled = new Set();
createInterface({ input: process.stdin }).on("line", (line) => {
  const message = JSON.parse(line);
  if (message.method === "$/cancel") {
    cancelled.add(message.params.id);
    return;
  }
  const { id, method, params } = message;
  if (method === "shutdown") {
    send({ id, result: { ok: true } });
    if (mode !== "ignore-shutdown") setTimeout(() => process.exit(0), 10);
    return;
  }
  if (method === "echo") send({ id, result: params });
  else if (method === "crash") process.exit(3);
  else if (method === "mute") cancelled.add(`mute-${id}`);
  else if (method === "boom") send({ id, error: { code: -32602, message: "bad", data: { x: 1 } } });
  else if (method === "emit") {
    send({ event: "test:event", payload: { n: 1 } });
    send({ id, result: "emitted" });
  } else if (method === "huge") process.stdout.write(`${"x".repeat(2000)}\n`);
  else send({ id, error: { code: -32601, message: "no" } });
});
process.stdin.on("end", () => process.exit(0));
