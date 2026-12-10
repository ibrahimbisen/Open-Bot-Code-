// Starts the Rust database helper when at least one CODEBOT_RUST_DB_<AREA> switch is on, BEFORE the TypeScript
// `CodeBotDatabase` opens the file. Rust runs the pre-upgrade backup and the migrations first (one migrator); TS then
// opens the same file and finds nothing to migrate. Returns null when every switch is off or the helper cannot start
// (then TS owns everything, as without the switches). The start does not block the thread: `db:init` (backup and
// migrations) is awaited, so a helper that does not start costs a warning, not a frozen app.
import { anyRustDbArea, type RustDbArea, rustDbAreaEnabled, rustDbAreaEnv } from "./db";
import { useRustAgentStateBackend } from "./db-agentstate";
import { useRustBrowserBackend } from "./db-browser";
import { useRustChannelsBackend } from "./db-channels";
import { useRustCrmBackend } from "./db-crm";
import { useRustMailboxBackend } from "./db-mailbox";
import { useRustMcpBackend } from "./db-mcp";
import { useRustMemoryBackend } from "./db-memory";
import { useRustMessagingBackend } from "./db-messaging";
import { useRustProjectsBackend } from "./db-projects";
import { useRustRosterBackend } from "./db-roster";
import { useRustRoutineExtrasBackend } from "./db-routineextras";
import { useRustRoutinesBackend } from "./db-routines";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";
import { useRustThreadsBackend } from "./db-threads";
import { useRustUsageBackend } from "./db-usage";
import { useRustWorkflowsBackend } from "./db-workflows";

export interface RustMainDbHandle {
  db: SyncRustDb;
  areas: RustDbArea[];
  close(): void;
}

export interface RustMainDbLogger {
  info(message: string): void;
  warn(message: string): void;
}

/** `db:init` runs the pre-upgrade backup and the migrations of a database of any size. */
const INIT_TIMEOUT_MS = 300_000;

export async function startRustMainDb(options: {
  userData: string;
  appVersion: string;
  logger?: RustMainDbLogger;
  env?: NodeJS.ProcessEnv;
}): Promise<RustMainDbHandle | null> {
  const env = options.env ?? process.env;
  if (!anyRustDbArea(env)) return null;
  let db: SyncRustDb | null = null;
  // Until `db:init` answered, a failure is reported once, below ("did not start"), not by `onGone`.
  let started = false;
  try {
    db = createSyncRustDb({
      binary: resolveMainDbBinary(env),
      env: { CODEBOT_USER_DATA: options.userData, ...rustDbAreaEnv(env) },
      // A helper that dies is restarted (db-sync.ts); this runs only when it died or timed out too often to go on.
      onGone: () => {
        if (!started) return;
        options.logger?.warn(
          "The Rust database helper stopped too often (or did not answer) and is not used any more: calls of the Rust database areas fail until the app restarts.",
        );
      },
    });
    await db.callAsync("db:init", { userData: options.userData, appVersion: options.appVersion }, INIT_TIMEOUT_MS);
    started = true;
  } catch (error) {
    options.logger?.warn(
      `A CODEBOT_RUST_DB_* switch is on, but the Rust database helper did not start (${error instanceof Error ? error.message : String(error)}). The database stays on TypeScript.`,
    );
    db?.close();
    return null;
  }
  const helper = db;
  const areas = (
    [
      "memory",
      "roster",
      "usage",
      "threads",
      "routines",
      "mcp",
      "workflows",
      "channels",
      "agentstate",
      "browser",
      "messaging",
      "projects",
      "routineextras",
      "mailbox",
      "crm",
    ] as const
  ).filter((area) => rustDbAreaEnabled(area, env));
  if (areas.includes("memory")) useRustMemoryBackend(helper);
  if (areas.includes("roster")) useRustRosterBackend(helper);
  if (areas.includes("usage")) useRustUsageBackend(helper);
  if (areas.includes("threads")) useRustThreadsBackend(helper);
  if (areas.includes("routines")) useRustRoutinesBackend(helper);
  if (areas.includes("mcp")) useRustMcpBackend(helper);
  if (areas.includes("workflows")) useRustWorkflowsBackend(helper);
  if (areas.includes("channels")) useRustChannelsBackend(helper);
  if (areas.includes("agentstate")) useRustAgentStateBackend(helper);
  if (areas.includes("browser")) useRustBrowserBackend(helper);
  if (areas.includes("messaging")) useRustMessagingBackend(helper);
  if (areas.includes("projects")) useRustProjectsBackend(helper);
  if (areas.includes("routineextras")) useRustRoutineExtrasBackend(helper);
  if (areas.includes("mailbox")) useRustMailboxBackend(helper);
  if (areas.includes("crm")) useRustCrmBackend(helper);
  options.logger?.info(`Rust database areas on: ${areas.join(", ")}.`);
  return { db: helper, areas, close: () => helper.close() };
}
