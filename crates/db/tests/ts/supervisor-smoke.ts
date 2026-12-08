// Run: CODEBOT_DB_HOST_BIN=<path to codebot-db-host> node --disable-warning=ExperimentalWarning crates/db/tests/ts/supervisor-smoke.ts
// Drives the unchanged TS supervisor with the Rust host: normal statement, kill-on-block, restart after kill.
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { AGENT_DATABASE_LIMITS } from "../../../../src/backend/agent-data/agent-database-protocol";
import { AgentDatabaseSupervisor } from "../../../../src/backend/agent-data/agent-database-supervisor";
import { spawnRustAgentDatabaseHost } from "../../../../src/main/rust-bridge/db";

const dir = mkdtempSync(join(tmpdir(), "rust-db-smoke-"));
const databasePath = join(dir, "s.db");
const limits = { maxRows: 500, maxResultBytes: 256000, maxCellChars: 2000, maxPageCount: 65536, busyTimeoutMs: 2000 };
let starts = 0;
const supervisor = new AgentDatabaseSupervisor({
  spawnHost: () => { starts++; return spawnRustAgentDatabaseHost(); },
  statementDeadlineMs: 1000,
});
const run = (sql: string, mode: "read" | "write" = "write", provision = false) =>
  Effect.runPromise(supervisor.send({ kind: "statement", databasePath, mode, provision, protectedTables: [], sql, parameters: [], limits }));
const ok = (cond: boolean, what: string) => { if (!cond) { console.error("FAIL", what); process.exitCode = 1; } else console.log("ok  ", what); };

ok((await run("CREATE TABLE t (a)", "write", true)).ok, "create");
await run("INSERT INTO t VALUES (1)");
const sel = await run("SELECT a FROM t", "read");
ok(sel.ok && JSON.stringify(sel.result.rows) === "[[1]]", "select through supervisor");
const t0 = Date.now();
const slow = await run("WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c) SELECT count(*) FROM c", "read");
ok(!slow.ok && slow.failure.message.includes("ran longer than allowed") && Date.now() - t0 < 3000, `blocked statement killed in ${Date.now() - t0} ms`);
const after = await run("SELECT a FROM t", "read");
ok(after.ok && starts === 2, `host restarted after kill (starts=${starts})`);
supervisor.dispose();
void AGENT_DATABASE_LIMITS;
