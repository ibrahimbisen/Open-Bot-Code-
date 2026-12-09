// The statement helpers of an area behind a CODEBOT_RUST_DB_<AREA> switch whose Rust side is a statement catalogue
// (`db:<area>.q`, input `{op, args}`; see crates/db/src/area_sql.rs). Each call runs the catalogue entry on Rust when the
// area's guard allows it (switch on, no open TS transaction), else the same SQL on the TS connection.
import type { DynamicRecord } from "@codebot/contracts/runtime-values";
import type { AreaRust } from "./area-route";
import type { DatabaseCore } from "./database-core";
import { databaseRow, databaseRows } from "./database-rows";

export type Bound = string | number | null;

/** `rustArgs` are the arguments of the catalogue entry when they differ from the TS statement's (a list in `json_each`). */
export interface AreaStatements {
  all(op: string, sql: string, args: readonly Bound[], rustArgs?: readonly Bound[]): DynamicRecord[];
  get(op: string, sql: string, args: readonly Bound[], rustArgs?: readonly Bound[]): DynamicRecord | null;
  /** The number of changed rows. */
  exec(op: string, sql: string, args: readonly Bound[], rustArgs?: readonly Bound[]): number;
}

export function areaStatements(
  database: Pick<DatabaseCore, "connection">,
  goesToRust: (core: Pick<DatabaseCore, "connection">) => AreaRust | null,
  method: string,
): AreaStatements {
  return {
    all: (op, sql, args, rustArgs = args) => {
      const rust = goesToRust(database);
      return databaseRows(
        rust ? rust.call(method, { op, args: rustArgs }) : database.connection.prepare(sql).all(...args),
      );
    },
    get: (op, sql, args, rustArgs = args) => {
      const rust = goesToRust(database);
      return databaseRow(
        rust ? rust.call(method, { op, args: rustArgs }) : database.connection.prepare(sql).get(...args),
      );
    },
    exec: (op, sql, args, rustArgs = args) => {
      const rust = goesToRust(database);
      return rust
        ? rust.call<number>(method, { op, args: rustArgs })
        : Number(database.connection.prepare(sql).run(...args).changes);
    },
  };
}
