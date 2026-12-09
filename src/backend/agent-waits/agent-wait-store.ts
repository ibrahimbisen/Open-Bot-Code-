import { INPUT_LIMITS } from "@codebot/contracts/input-limits";
import type { AgentWait } from "@codebot/contracts/ipc";
import type { DynamicRecord } from "@codebot/contracts/runtime-values";
import { sourceText } from "@codebot/i18n/source";
import type { CodeBotDatabase } from "../codebot-database";
import { agentStateGoToRust } from "../database/agentstate-route";
import {
  databaseRow,
  databaseRows,
  optionalStringColumn,
  requiredNumberColumn,
  requiredStringColumn,
} from "../database/database-rows";

export class AgentWaitError extends Error {}

export class AgentWaitLimitError extends AgentWaitError {}

export interface AgentWaitStoreOptions {
  database: CodeBotDatabase;
  createId?: () => string;
  now?: () => Date;
}

export interface OpenAgentWaitInput {
  agentId: string;
  requestMessageId: string;
  requestText: string;
  note: string;
  routineId: string | null;
}

export class AgentWaitStore {
  readonly #database: CodeBotDatabase;
  readonly #createId: () => string;
  readonly #now: () => Date;

  constructor(options: AgentWaitStoreOptions) {
    this.#database = options.database;
    this.#createId = options.createId ?? (() => crypto.randomUUID());
    this.#now = options.now ?? (() => new Date());
  }

  /** Rust answers (`db:agentstate.waits.*`) only outside a TS save step; `null` means the TS SQL below runs. */
  #rust() {
    return agentStateGoToRust(this.#database);
  }

  list(agentId: string): AgentWait[] {
    const rust = this.#rust();
    if (rust) return rust.call<AgentWait[]>("db:agentstate.waits.list", { agentId });
    return databaseRows(
      this.#database.connection
        .prepare("SELECT * FROM agent_waits WHERE agent_id = ? ORDER BY created_at, wait_id")
        .all(agentId),
    ).map(toWait);
  }

  get(agentId: string, waitId: string): AgentWait | null {
    const rust = this.#rust();
    if (rust) return rust.call<AgentWait | null>("db:agentstate.waits.get", { agentId, waitId });
    const row = databaseRow(
      this.#database.connection
        .prepare("SELECT * FROM agent_waits WHERE agent_id = ? AND wait_id = ?")
        .get(agentId, waitId),
    );
    return row ? toWait(row) : null;
  }

  open(input: OpenAgentWaitInput): AgentWait {
    const waitId = this.#createId();
    const rust = this.#rust();
    if (rust) {
      const reply = rust.call<{ status: "ok"; wait: AgentWait } | { status: "limit" }>("db:agentstate.waits.open", {
        waitId,
        agentId: input.agentId,
        requestMessageId: input.requestMessageId,
        requestText: input.requestText,
        note: input.note,
        routineId: input.routineId,
        now: this.#now().toISOString(),
        limit: INPUT_LIMITS.agentWaits,
      });
      if (reply.status === "limit")
        throw new AgentWaitLimitError(sourceText("error.backend.agentWaitLimit", { count: INPUT_LIMITS.agentWaits }));
      return reply.wait;
    }
    const inserted = this.#database.connection
      .prepare(
        `INSERT INTO agent_waits (wait_id, agent_id, request_delivery_id, request_text, note, routine_id, created_at)
         SELECT ?, ?, ?, ?, ?, ?, ?
         WHERE (SELECT COUNT(*) FROM agent_waits WHERE agent_id = ?) < ?`,
      )
      .run(
        waitId,
        input.agentId,
        input.requestMessageId,
        input.requestText,
        input.note,
        input.routineId,
        this.#now().toISOString(),
        input.agentId,
        INPUT_LIMITS.agentWaits,
      );
    if (inserted.changes === 0)
      throw new AgentWaitLimitError(sourceText("error.backend.agentWaitLimit", { count: INPUT_LIMITS.agentWaits }));
    const wait = this.get(input.agentId, waitId);
    if (!wait) throw new Error("The new wait is missing.");
    return wait;
  }

  count(agentId: string): number {
    const rust = this.#rust();
    if (rust) return rust.call<number>("db:agentstate.waits.count", { agentId });
    const row = databaseRow(
      this.#database.connection.prepare("SELECT COUNT(*) AS waits FROM agent_waits WHERE agent_id = ?").get(agentId),
    );
    return row ? requiredNumberColumn(row, "waits") : 0;
  }

  countByAgent(): Map<string, number> {
    const rust = this.#rust();
    if (rust) return new Map(rust.call<[string, number][]>("db:agentstate.waits.countByAgent"));
    const rows = databaseRows(
      this.#database.connection.prepare("SELECT agent_id, COUNT(*) AS waits FROM agent_waits GROUP BY agent_id").all(),
    );
    return new Map(rows.map((row) => [requiredStringColumn(row, "agent_id"), requiredNumberColumn(row, "waits")]));
  }

  delete(agentId: string, waitId: string): boolean {
    const rust = this.#rust();
    if (rust) return rust.call<boolean>("db:agentstate.waits.delete", { agentId, waitId });
    return (
      this.#database.connection
        .prepare("DELETE FROM agent_waits WHERE agent_id = ? AND wait_id = ?")
        .run(agentId, waitId).changes > 0
    );
  }

  forRoutineRun(agentId: string, routineId: string): AgentWait[] {
    const rust = this.#rust();
    if (rust) return rust.call<AgentWait[]>("db:agentstate.waits.forRoutineRun", { agentId, routineId });
    return databaseRows(
      this.#database.connection
        .prepare(
          `SELECT * FROM agent_waits WHERE agent_id = ? AND (routine_id IS NULL OR routine_id = ?)
           ORDER BY created_at, wait_id`,
        )
        .all(agentId, routineId),
    ).map(toWait);
  }

  markWoken(agentId: string, waitIds: readonly string[], deliveryId: string): void {
    if (waitIds.length === 0) return;
    const rust = this.#rust();
    if (rust) {
      rust.call("db:agentstate.waits.markWoken", {
        agentId,
        waitIds,
        deliveryId,
        now: this.#now().toISOString(),
      });
      return;
    }
    this.#database.connection
      .prepare(
        `UPDATE agent_waits SET woken_at = ?, wake_delivery_id = ?
         WHERE agent_id = ? AND wait_id IN (${waitIds.map(() => "?").join(", ")})`,
      )
      .run(this.#now().toISOString(), deliveryId, agentId, ...waitIds);
  }

  wokenBy(deliveryId: string): AgentWait[] {
    const rust = this.#rust();
    if (rust) return rust.call<AgentWait[]>("db:agentstate.waits.wokenBy", { deliveryId });
    return databaseRows(
      this.#database.connection
        .prepare("SELECT * FROM agent_waits WHERE wake_delivery_id = ? ORDER BY created_at, wait_id")
        .all(deliveryId),
    ).map(toWait);
  }
}

function toWait(row: DynamicRecord): AgentWait {
  return {
    id: requiredStringColumn(row, "wait_id"),
    agentId: requiredStringColumn(row, "agent_id"),
    note: requiredStringColumn(row, "note"),
    requestMessageId: requiredStringColumn(row, "request_delivery_id"),
    requestText: requiredStringColumn(row, "request_text"),
    routineId: optionalStringColumn(row, "routine_id"),
    createdAt: requiredStringColumn(row, "created_at"),
    wokenAt: optionalStringColumn(row, "woken_at"),
    wakeDeliveryId: optionalStringColumn(row, "wake_delivery_id"),
  };
}
