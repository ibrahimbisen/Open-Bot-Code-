// Records golden transcripts from the TS host. Usage: node record.mjs [out.jsonl]
// Needs Node 24 (node:sqlite) and node_modules (effect). Requests come from cases.json.
import { spawn } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";

const here = import.meta.dirname;
const host = resolve(here, "../../../../src/backend/agent-data/agent-database-host.ts");
const steps = JSON.parse(readFileSync(join(here, "cases.json"), "utf8"));
const dir = mkdtempSync(join(tmpdir(), "golden-"));
const child = spawn("node", ["--disable-warning=ExperimentalWarning", host], { stdio: ["pipe", "pipe", "inherit"] });
const lines = [];
let waiter = null;
createInterface({ input: child.stdout }).on("line", (l) => { lines.push(l); waiter?.(); });
const next = async () => { while (!lines.length) await new Promise((r) => (waiter = r)); return lines.shift(); };
const out = [];
out.push(JSON.stringify({ response: JSON.parse(await next()) }));
let id = 1;
for (const step of steps) {
  if (step.setup) {
    const p = join(dir, step.setup.file);
    if (step.setup.text) writeFileSync(p, step.setup.text);
    else { const d = new DatabaseSync(p); for (const s of step.setup.sql) d.exec(s); d.close(); }
    out.push(JSON.stringify({ setup: step.setup }));
    continue;
  }
  const request = { ...step.request, id: id++ };
  const text = JSON.stringify(request);
  child.stdin.write(text.replaceAll("{{DIR}}", dir) + "\n");
  const response = (await next()).replaceAll(dir, "{{DIR}}");
  out.push(JSON.stringify({ request: step.request, id: request.id, response: JSON.parse(response) }));
}
child.stdin.end();
writeFileSync(process.argv[2] ?? join(here, "ts-host.golden.jsonl"), out.join("\n") + "\n");
rmSync(dir, { recursive: true, force: true });
