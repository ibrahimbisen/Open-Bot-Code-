// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust helper; the parity fixtures pin the shape.
// Thread tables on the Rust `db:threads.*` endpoints (CODEBOT_RUST_DB_THREADS).
// Rule "threads go to Rust only outside TS save steps": see database/threads-route.ts and status/p4-db.md.
import {
  type StoredThreadSummary,
  setThreadSummariesBackend,
  type ThreadSummariesBackend,
} from "../../backend/database/thread-summaries";
import { setThreadsRust } from "../../backend/database/threads-route";
import type { SyncRustDb } from "./db-sync";

export class RustThreadSummaries implements ThreadSummariesBackend {
  readonly #db: SyncRustDb;

  constructor(db: SyncRustDb) {
    this.#db = db;
  }

  save(summary: StoredThreadSummary): StoredThreadSummary {
    // The payload text is what `JSON.stringify(summary)` gives, so the stored event equals the TS one.
    return this.#db.call("db:threads.saveSummary", { ...summary, payloadJson: JSON.stringify(summary) });
  }

  latest(threadId: string): StoredThreadSummary | null {
    return this.#db.call("db:threads.latestSummary", { threadId });
  }
}

export function useRustThreadsBackend(db: SyncRustDb): void {
  setThreadSummariesBackend(new RustThreadSummaries(db));
  // The routed thread methods ask `threadsGoToRust` (rule "threads go to Rust only outside TS save steps").
  setThreadsRust({ call: (method, params) => db.call(method, params) });
}
