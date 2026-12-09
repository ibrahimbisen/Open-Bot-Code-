// biome-ignore-all lint/plugin: the proxy delegates property reads and calls to one of two backends of the same type.
// Shared by the memory, roster and usage switches (CODEBOT_RUST_DB_MEMORY|ROSTER|USAGE), the same rule as threads:
// "go to Rust only outside TS save steps" (database/threads-route.ts, status/p4-db.md).
//
// A TS save step (BEGIN IMMEDIATE on the connection, for example `withDatabaseTransaction`) holds the write lock of
// codebot.db. A Rust call made inside it would wait on that lock until the busy timeout (a freeze), and its write
// would escape the TS transaction (a rollback could not undo it). Inside a save step the unchanged TS code runs on
// the same file. Each area has its own guard (`memoryGoToRust`, `rosterGoToRust`, `usageGoToRust`) built on this check.
import type { DatabaseCore } from "./database-core";

/** True when `core` has no open TS transaction. */
export function outsideTsTransaction(core: Pick<DatabaseCore, "connection">): boolean {
  return !core.connection.isTransaction;
}

/**
 * An object whose methods run on `rust` when `goesToRust()` is true at call time, else on `ts`. A method that only one
 * side has (the optional `commitRemember`) is hidden when the call would not go to Rust, so callers take the full TS path.
 */
export function routedBackend<Backend extends object>(ts: Backend, rust: Backend, goesToRust: () => boolean): Backend {
  return new Proxy(ts, {
    get(_target, property) {
      const side = goesToRust() ? rust : ts;
      const value = Reflect.get(side, property);
      if (typeof value === "function") return (...args: unknown[]) => Reflect.apply(value, side, args);
      return value;
    },
  });
}

/** The Rust calls of an area that has no typed wrapper of its own. */
export interface AreaRust {
  call<T = never>(method: string, params?: unknown): T;
}

/** `rust` when it is set AND `core` has no open TS transaction; else `null` (the TS code runs). */
export function areaGoesToRust(rust: AreaRust | null, core: Pick<DatabaseCore, "connection">): AreaRust | null {
  return rust !== null && outsideTsTransaction(core) ? rust : null;
}
