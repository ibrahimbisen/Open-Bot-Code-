// Usage: node bench.mjs ts|rust [path-to-codebot-db-host]   (Node 24)
// 100k-row insert (one statement), 3000 point reads, 300 reads of 500 rows, 2000 single-row writes.
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";

const [kind, bin] = process.argv.slice(2);
const child = kind === "rust"
  ? spawn(bin, [], { stdio: ["pipe", "pipe", "inherit"] })
  : spawn("node", ["--disable-warning=ExperimentalWarning", resolve(import.meta.dirname, "../../../../src/backend/agent-data/agent-database-host.ts")], { stdio: ["pipe", "pipe", "inherit"] });
const dir = mkdtempSync(join(tmpdir(), "bench-"));
const databasePath = join(dir, "b.db");
const pending = new Map();
let ready;
const readyP = new Promise((r) => (ready = r));
createInterface({ input: child.stdout }).on("line", (l) => {
  const m = JSON.parse(l);
  if (m.kind === "ready") return ready();
  pending.get(m.id)?.(m); pending.delete(m.id);
});
await readyP;
let id = 0;
const limits = { maxRows: 500, maxResultBytes: 256000, maxCellChars: 2000, maxPageCount: 65536, busyTimeoutMs: 2000 };
const call = (sql, mode = "write", provision = false, parameters = []) => new Promise((res) => {
  const i = ++id; pending.set(i, res);
  child.stdin.write(JSON.stringify({ kind: "statement", id: i, databasePath, mode, provision, protectedTables: [], sql, parameters, limits }) + "\n");
});
const time = async (name, fn) => { const t = performance.now(); await fn(); console.log(`${kind} ${name}: ${(performance.now() - t).toFixed(0)} ms`); };
await call("CREATE TABLE t (id INTEGER PRIMARY KEY, a TEXT, b REAL)", "write", true);
await time("insert 100k rows", () => call("WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c WHERE x<100000) INSERT INTO t SELECT x, 'row ' || x, x * 1.5 FROM c"));
await time("3000 point reads", async () => { for (let n = 0; n < 3000; n++) await call("SELECT a, b FROM t WHERE id = ?", "read", false, [n * 31 + 1]); });
await time("300 reads x 500 rows", async () => { for (let n = 0; n < 300; n++) await call("SELECT * FROM t WHERE id > ? LIMIT 500", "read", false, [n * 100]); });
await time("2000 single-row writes", async () => { for (let n = 0; n < 2000; n++) await call("UPDATE t SET b = ? WHERE id = ?", "write", false, [n, n + 1]); });
child.stdin.end();
rmSync(dir, { recursive: true, force: true });
