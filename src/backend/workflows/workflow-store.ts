import {
  isRoutineSchedule,
  isWorkflowEdge,
  isWorkflowGraph,
  isWorkflowNode,
  nodeAgentId,
  type RoutineSchedule,
  WORKFLOW_AUTO_VERSION_INTERVAL_MS,
  WORKFLOW_FORMAT,
  WORKFLOW_MAX_VERSIONS,
  WORKFLOW_RUN_STATUSES,
  WORKFLOW_VERSION_KINDS,
  type WorkflowDetail,
  type WorkflowEdge,
  type WorkflowGraph,
  type WorkflowGraphProblem,
  type WorkflowNode,
  type WorkflowSaveResult,
  type WorkflowSummary,
  type WorkflowTriggerState,
  type WorkflowVersion,
  type WorkflowVersionKind,
  workflowGraphFormat,
  workflowGraphProblem,
  workflowUnknownFields,
} from "@codebot/contracts/ipc";
import { type DynamicRecord, isDynamicRecord, isOneOf } from "@codebot/contracts/runtime-values";
import { sourceText } from "@codebot/i18n/source";
import { Schema } from "effect";
import type { CodeBotDatabase } from "../codebot-database";
import {
  checkedColumn,
  databaseRow,
  databaseRows,
  optionalStringColumn,
  requiredNumberColumn,
  requiredStringColumn,
} from "../database/database-rows";
import { workflowsGoToRust } from "../database/workflows-route";
import type { RustWrite } from "./workflow-github-store";
import { nodeTimezone } from "./workflow-graph";
import { workflowTransaction } from "./workflow-transaction";

export class WorkflowStoreError extends Schema.TaggedError<WorkflowStoreError>()("WorkflowStoreError", {
  code: Schema.Literals(["missing", "refused"]),
  message: Schema.String,
}) {}

const NO_OPEN_RUN = `NOT EXISTS (SELECT 1 FROM workflow_runs AS r WHERE r.workflow_id = t.workflow_id
  AND r.status IN ('running', 'approval', 'stopping'))`;

const STORED_TRIGGER_KINDS = ["manual", "schedule", "webhook"] as const;
type StoredTriggerKind = (typeof STORED_TRIGGER_KINDS)[number];

const PROBLEM_TEXT = {
  annotation: "error.workflow.annotation",
  port: "error.workflow.port",
  branch: "error.workflow.branch",
  "condition-branch": "error.workflow.conditionBranch",
  duplicate: "error.workflow.duplicateEdge",
} as const satisfies Record<WorkflowGraphProblem, string>;

export interface DueWorkflowTrigger {
  workflowId: string;
  nodeId: string;
  schedule: RoutineSchedule;
  timezone: string | null;
  dueAt: string;
}

export interface WorkflowStoreOptions {
  database: CodeBotDatabase;
  createId?: () => string;
  nextDueAt?: (schedule: RoutineSchedule, timezone: string | null, now: Date) => string | null;
}

export class WorkflowStore {
  readonly #database: CodeBotDatabase;
  readonly #createId: () => string;
  readonly #nextDueAt: (schedule: RoutineSchedule, timezone: string | null, now: Date) => string | null;

  constructor(options: WorkflowStoreOptions) {
    this.#database = options.database;
    this.#createId = options.createId ?? (() => crypto.randomUUID());
    this.#nextDueAt = options.nextDueAt ?? (() => null);
  }

  list(): WorkflowSummary[] {
    return this.#rows("summaries", {}, `${SUMMARY_SELECT} ORDER BY w.updated_at DESC, w.workflow_id`).map(toSummary);
  }

  listWithGraphs(): { summary: WorkflowSummary; graph: WorkflowGraph; needsNewerApp?: true }[] {
    const rows = this.#rows("summaries", {}, `${SUMMARY_SELECT} ORDER BY w.updated_at DESC, w.workflow_id`);
    const nodes = byWorkflow(
      this.#rows("allNodes", {}, "SELECT * FROM workflow_nodes ORDER BY workflow_id, position, node_id"),
    );
    const edges = byWorkflow(
      this.#rows("allEdges", {}, "SELECT * FROM workflow_edges ORDER BY workflow_id, position, edge_id"),
    );
    return rows.map((row) => {
      const workflowId = requiredStringColumn(row, "workflow_id");
      const stored = toGraph(nodes.get(workflowId) ?? [], edges.get(workflowId) ?? [], row.strokes_json);
      return { summary: toSummary(row), graph: stored.graph, ...(stored.unreadable ? { needsNewerApp: true } : {}) };
    });
  }

  workflowsOfAgent(agentId: string): string[] {
    return this.#rows(
      "workflowsOfAgent",
      { agentId },
      "SELECT DISTINCT workflow_id FROM workflow_nodes WHERE agent_id = ? ORDER BY workflow_id",
      agentId,
    ).map((row) => requiredStringColumn(row, "workflow_id"));
  }

  detail(workflowId: string): WorkflowDetail | null {
    const row = this.#row("summary", { workflowId }, `${SUMMARY_SELECT} WHERE w.workflow_id = ?`, workflowId);
    if (!row) return null;
    const stored = this.#graph(workflowId, row.strokes_json);
    return {
      summary: toSummary(row),
      graph: stored.graph,
      revision: requiredNumberColumn(row, "graph_revision"),
      triggers: this.#triggers(workflowId),
      format: workflowGraphFormat(stored.graph),
      hostFormat: WORKFLOW_FORMAT,
      ...(stored.unreadable ? { needsNewerApp: true } : {}),
    };
  }

  create(
    input: { title: string; graph?: WorkflowGraph; paused?: true },
    now = new Date(),
    values: "new" | "saved" = "new",
  ): WorkflowDetail {
    const graph = input.graph ?? { nodes: [], edges: [], strokes: [] };
    assertRunnable(graph);
    if (values === "new") assertKnownValues(graph, () => this.#savedNodes(graph.nodes));
    const workflowId = this.#createId();
    const rust = workflowsGoToRust(this.#database);
    if (rust) {
      rust.call("db:workflows.create", {
        workflowId,
        title: input.title.trim(),
        paused: input.paused === true,
        now: now.toISOString(),
        plan: this.#plan(graph, now),
      });
      return this.#requireDetail(workflowId);
    }
    return this.#transaction(() => {
      const at = now.toISOString();
      this.#database.connection
        .prepare("INSERT INTO workflows (workflow_id, title, paused, created_at, updated_at) VALUES (?, ?, ?, ?, ?)")
        .run(workflowId, input.title.trim(), input.paused ? 1 : 0, at, at);
      this.#writeGraph(workflowId, graph, now);
      return this.#requireDetail(workflowId);
    });
  }

  rename(workflowId: string, title: string, now = new Date()): WorkflowSummary {
    const rust = workflowsGoToRust(this.#database);
    const changes = rust
      ? rust.call<number>("db:workflows.rename", { workflowId, title: title.trim(), now: now.toISOString() })
      : Number(
          this.#database.connection
            .prepare("UPDATE workflows SET title = ?, updated_at = ? WHERE workflow_id = ?")
            .run(title.trim(), now.toISOString(), workflowId).changes,
        );
    if (changes === 0) throw missing();
    return this.#requireDetail(workflowId).summary;
  }

  setPaused(workflowId: string, paused: boolean, now = new Date()): WorkflowSummary {
    const rust = workflowsGoToRust(this.#database);
    const changes = rust
      ? rust.call<number>("db:workflows.setPaused", { workflowId, paused, now: now.toISOString() })
      : Number(
          this.#database.connection
            .prepare("UPDATE workflows SET paused = ?, updated_at = ? WHERE workflow_id = ?")
            .run(paused ? 1 : 0, now.toISOString(), workflowId).changes,
        );
    if (changes === 0) throw missing();
    return this.#requireDetail(workflowId).summary;
  }

  remove(workflowId: string, now = new Date()): boolean {
    const rust = workflowsGoToRust(this.#database);
    if (rust) return rust.call<boolean>("db:workflows.remove", { workflowId, now: now.toISOString() });
    return this.#transaction(() => {
      this.#database.connection
        .prepare(
          `INSERT OR IGNORE INTO projection_webhook_route_revocations (route_id, created_at)
           SELECT route_id, ? FROM workflow_trigger_webhooks WHERE workflow_id = ?`,
        )
        .run(now.toISOString(), workflowId);
      const result = this.#database.connection.prepare("DELETE FROM workflows WHERE workflow_id = ?").run(workflowId);
      return Number(result.changes) > 0;
    });
  }

  saveGraph(workflowId: string, baseRevision: number, graph: WorkflowGraph, now = new Date()): WorkflowSaveResult {
    assertRunnable(graph);
    const rust = workflowsGoToRust(this.#database);
    if (rust) {
      if (this.#revision(workflowId) !== baseRevision) return { ok: false, conflict: this.#requireDetail(workflowId) };
      const saved = this.#requireDetail(workflowId);
      this.#refusePlaceholders(workflowId, saved, graph);
      assertKnownValues(graph, () => saved.graph.nodes);
      const result = rust.call<{ status: "ok" | "conflict" | "missing"; revision?: number }>("db:workflows.saveGraph", {
        workflowId,
        baseRevision,
        plan: this.#plan(graph, now),
        now: now.toISOString(),
        versionId: this.#createId(),
        intervalMs: WORKFLOW_AUTO_VERSION_INTERVAL_MS,
        maxVersions: WORKFLOW_MAX_VERSIONS,
        graphJson: JSON.stringify(graph),
      });
      if (result.status === "missing") throw missing();
      if (result.status === "conflict") return { ok: false, conflict: this.#requireDetail(workflowId) };
      return { ok: true, revision: result.revision ?? baseRevision + 1 };
    }
    return this.#transaction(() => {
      const revision = this.#revision(workflowId);
      if (revision !== baseRevision) return { ok: false, conflict: this.#requireDetail(workflowId) };
      const saved = this.#requireDetail(workflowId);
      this.#refusePlaceholders(workflowId, saved, graph);
      assertKnownValues(graph, () => saved.graph.nodes);
      this.#writeGraph(workflowId, graph, now);
      const next = this.#bumpRevision(workflowId, now);
      const last = this.#lastVersionAt(workflowId);
      if (last === null || now.getTime() - last >= WORKFLOW_AUTO_VERSION_INTERVAL_MS)
        this.#addVersion(workflowId, next, "auto", graph, now);
      return { ok: true, revision: next };
    });
  }

  nextTriggerDueAt(): string | null {
    const row = this.#row(
      "nextTriggerDueAt",
      {},
      `SELECT MIN(t.next_due_at) AS due FROM workflow_triggers AS t
       WHERE t.kind = 'schedule' AND t.next_due_at IS NOT NULL AND ${NO_OPEN_RUN}`,
    );
    return row ? optionalStringColumn(row, "due") : null;
  }

  dueTriggers(now: Date): DueWorkflowTrigger[] {
    return this.#rows(
      "dueTriggers",
      { now: now.toISOString() },
      `SELECT t.workflow_id, t.node_id, t.schedule_json, t.timezone, t.next_due_at FROM workflow_triggers AS t
       WHERE t.kind = 'schedule' AND t.next_due_at IS NOT NULL AND t.next_due_at <= ? AND ${NO_OPEN_RUN}
       ORDER BY t.next_due_at, t.workflow_id, t.node_id`,
      now.toISOString(),
    ).flatMap((row) => {
      const schedule = JSON.parse(optionalStringColumn(row, "schedule_json") ?? "null");
      if (!isRoutineSchedule(schedule)) return [];
      return [
        {
          workflowId: requiredStringColumn(row, "workflow_id"),
          nodeId: requiredStringColumn(row, "node_id"),
          schedule,
          timezone: optionalStringColumn(row, "timezone"),
          dueAt: requiredStringColumn(row, "next_due_at"),
        },
      ];
    });
  }

  advanceTrigger(due: DueWorkflowTrigger, nextDueAt: string | null, now = new Date()): boolean {
    const rust = workflowsGoToRust(this.#database);
    if (rust) {
      return rust.call<boolean>("db:workflows.advanceTrigger", {
        workflowId: due.workflowId,
        nodeId: due.nodeId,
        dueAt: due.dueAt,
        nextDueAt,
        now: now.toISOString(),
      });
    }
    const result = this.#database.connection
      .prepare(
        `UPDATE workflow_triggers SET next_due_at = ?, updated_at = ?
         WHERE workflow_id = ? AND node_id = ? AND next_due_at = ?`,
      )
      .run(nextDueAt, now.toISOString(), due.workflowId, due.nodeId, due.dueAt);
    return Number(result.changes) > 0;
  }

  versions(workflowId: string): WorkflowVersion[] {
    return this.#rows(
      "versions",
      { workflowId },
      `SELECT version_id, graph_revision, kind, created_at FROM workflow_versions WHERE workflow_id = ?
       ORDER BY created_at DESC, version_id DESC`,
      workflowId,
    ).map(toVersion);
  }

  versionGraph(workflowId: string, versionId: string): WorkflowGraph | null {
    const row = this.#row(
      "versionGraph",
      { workflowId, versionId },
      "SELECT graph_json FROM workflow_versions WHERE workflow_id = ? AND version_id = ?",
      workflowId,
      versionId,
    );
    return row ? storedGraph(requiredStringColumn(row, "graph_json")) : null;
  }

  restoreVersion(workflowId: string, versionId: string, now = new Date()): WorkflowDetail {
    const rust = workflowsGoToRust(this.#database);
    if (rust) {
      const row = this.#row("versionGraph", { workflowId, versionId }, "");
      if (!row) throw new WorkflowStoreError({ code: "missing", message: sourceText("error.workflow.versionMissing") });
      const graph = storedGraph(requiredStringColumn(row, "graph_json"));
      assertRunnable(graph);
      const current = this.#requireDetail(workflowId);
      if (current.needsNewerApp) throw newerSteps();
      const result = rust.call<{ status: "ok" | "conflict" | "missing" }>("db:workflows.restore", {
        workflowId,
        expectedRevision: current.revision,
        plan: this.#plan(graph, now),
        now: now.toISOString(),
        versionId: this.#createId(),
        currentGraphJson: JSON.stringify(current.graph),
        maxVersions: WORKFLOW_MAX_VERSIONS,
      });
      if (result.status === "missing") throw missing();
      if (result.status === "conflict") return this.restoreVersion(workflowId, versionId, now);
      return this.#requireDetail(workflowId);
    }
    return this.#transaction(() => {
      const row = databaseRow(
        this.#database.connection
          .prepare("SELECT graph_json FROM workflow_versions WHERE workflow_id = ? AND version_id = ?")
          .get(workflowId, versionId),
      );
      if (!row) throw new WorkflowStoreError({ code: "missing", message: sourceText("error.workflow.versionMissing") });
      const graph = storedGraph(requiredStringColumn(row, "graph_json"));
      assertRunnable(graph);
      const current = this.#requireDetail(workflowId);
      if (current.needsNewerApp) throw newerSteps();
      this.#addVersion(workflowId, current.revision, "restore", current.graph, now);
      this.#writeGraph(workflowId, graph, now);
      this.#bumpRevision(workflowId, now);
      return this.#requireDetail(workflowId);
    });
  }

  /** The Rust call of `addRunVersion` (takes the version id now). */
  runVersionWrite(workflowId: string, revision: number, graph: WorkflowGraph, now: Date): RustWrite {
    return {
      op: "addRunVersion",
      input: {
        workflowId,
        revision,
        graphJson: JSON.stringify(graph),
        versionId: this.#createId(),
        now: now.toISOString(),
        maxVersions: WORKFLOW_MAX_VERSIONS,
      },
    };
  }

  addRunVersion(workflowId: string, revision: number, graph: WorkflowGraph, now = new Date()): void {
    const rust = workflowsGoToRust(this.#database);
    if (rust) {
      rust.call("db:workflows.addRunVersion", this.runVersionWrite(workflowId, revision, graph, now).input);
      return;
    }
    const newest = databaseRow(
      this.#database.connection
        .prepare(
          `SELECT graph_revision FROM workflow_versions WHERE workflow_id = ?
           ORDER BY created_at DESC, version_id DESC LIMIT 1`,
        )
        .get(workflowId),
    );
    if (newest && requiredNumberColumn(newest, "graph_revision") === revision) return;
    this.#addVersion(workflowId, revision, "run", graph, now);
  }

  #savedNodes(nodes: readonly WorkflowNode[]): WorkflowNode[] {
    const ids = [...new Set(nodes.map((node) => node.id))];
    if (ids.length === 0) return [];
    return this.#rows(
      "savedNodes",
      { ids },
      `SELECT * FROM workflow_nodes WHERE node_id IN (${ids.map(() => "?").join(", ")})`,
      ...ids,
    ).flatMap((row) => toNode(row) ?? []);
  }

  #graph(workflowId: string, strokesJson: unknown): StoredGraph {
    return toGraph(
      this.#rows(
        "nodes",
        { workflowId },
        "SELECT * FROM workflow_nodes WHERE workflow_id = ? ORDER BY position, node_id",
        workflowId,
      ),
      this.#rows(
        "edges",
        { workflowId },
        "SELECT * FROM workflow_edges WHERE workflow_id = ? ORDER BY position, edge_id",
        workflowId,
      ),
      strokesJson,
    );
  }

  #triggers(workflowId: string): WorkflowTriggerState[] {
    return this.#rows(
      "triggers",
      { workflowId },
      `SELECT t.node_id, t.kind, t.next_due_at, h.url FROM workflow_triggers AS t
       LEFT JOIN workflow_trigger_webhooks AS h ON h.workflow_id = t.workflow_id AND h.node_id = t.node_id
       WHERE t.workflow_id = ? ORDER BY t.node_id`,
      workflowId,
    ).map((row) => ({
      nodeId: requiredStringColumn(row, "node_id"),
      type: checkedColumn(row, "kind", STORED_TRIGGER_KINDS),
      nextDueAt: optionalStringColumn(row, "next_due_at"),
      webhookUrl: optionalStringColumn(row, "url"),
    }));
  }

  #refusePlaceholders(workflowId: string, saved: WorkflowDetail, graph: WorkflowGraph): void {
    if (saved.needsNewerApp) throw newerSteps();
    const stored = new Map(
      this.#rows(
        "nodeKinds",
        { workflowId },
        "SELECT node_id, kind FROM workflow_nodes WHERE workflow_id = ?",
        workflowId,
      ).map((row) => [requiredStringColumn(row, "node_id"), requiredStringColumn(row, "kind")]),
    );
    const placeholder = (node: WorkflowNode) =>
      node.kind === "note" && node.locked === true && (stored.get(node.id) ?? "note") !== "note";
    if (graph.nodes.some(placeholder)) throw newerSteps();
  }

  #writeGraph(workflowId: string, graph: WorkflowGraph, now: Date): void {
    const db = this.#database.connection;
    const at = now.toISOString();
    const kept = new Set(graph.nodes.map((node) => node.id));
    const desired = new Map(
      graph.nodes.flatMap((node) => {
        const kind = triggerKind(node);
        return kind ? [[node.id, { node, kind }] as const] : [];
      }),
    );
    const revoke = db.prepare(
      `INSERT OR IGNORE INTO projection_webhook_route_revocations (route_id, created_at)
       SELECT route_id, ? FROM workflow_trigger_webhooks WHERE workflow_id = ? AND node_id = ?`,
    );
    const existing = databaseRows(
      db
        .prepare("SELECT node_id, kind, schedule_json, timezone FROM workflow_triggers WHERE workflow_id = ?")
        .all(workflowId),
    );
    for (const row of existing) {
      const nodeId = requiredStringColumn(row, "node_id");
      const next = desired.get(nodeId);
      if (row.kind === "webhook" && next?.kind !== "webhook") {
        revoke.run(at, workflowId, nodeId);
        db.prepare("DELETE FROM workflow_trigger_webhooks WHERE workflow_id = ? AND node_id = ?").run(
          workflowId,
          nodeId,
        );
      }
      if (!next)
        db.prepare("DELETE FROM workflow_triggers WHERE workflow_id = ? AND node_id = ?").run(workflowId, nodeId);
    }
    for (const row of databaseRows(
      db.prepare("SELECT node_id FROM workflow_nodes WHERE workflow_id = ?").all(workflowId),
    )) {
      const nodeId = requiredStringColumn(row, "node_id");
      if (!kept.has(nodeId))
        db.prepare("DELETE FROM workflow_nodes WHERE workflow_id = ? AND node_id = ?").run(workflowId, nodeId);
    }
    db.prepare("DELETE FROM workflow_edges WHERE workflow_id = ?").run(workflowId);

    const upsertNode = db.prepare(
      `INSERT INTO workflow_nodes (workflow_id, node_id, position, kind, agent_id, x, y, width, height, font, locked,
         fields_json, schedule_json)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT(workflow_id, node_id) DO UPDATE SET position = excluded.position, kind = excluded.kind,
         agent_id = excluded.agent_id, x = excluded.x, y = excluded.y, width = excluded.width,
         height = excluded.height, font = excluded.font, locked = excluded.locked,
         fields_json = excluded.fields_json, schedule_json = excluded.schedule_json`,
    );
    graph.nodes.forEach((node, position) => {
      upsertNode.run(
        workflowId,
        node.id,
        position,
        node.kind,
        nodeAgentId(node),
        node.at.x,
        node.at.y,
        node.size?.width ?? null,
        node.size?.height ?? null,
        node.size?.font ?? null,
        node.locked ? 1 : 0,
        JSON.stringify(node.fields),
        node.schedule ? JSON.stringify(node.schedule) : null,
      );
    });
    const insertEdge = db.prepare(
      `INSERT INTO workflow_edges (workflow_id, edge_id, position, from_node_id, to_node_id, port_type, branch)
       VALUES (?, ?, ?, ?, ?, ?, ?)`,
    );
    graph.edges.forEach((edge, position) => {
      insertEdge.run(workflowId, edge.id, position, edge.from, edge.to, edge.type, edge.branch ?? null);
    });

    const previous = new Map(existing.map((row) => [requiredStringColumn(row, "node_id"), row]));
    const upsertTrigger = db.prepare(
      `INSERT INTO workflow_triggers (workflow_id, node_id, kind, timezone, schedule_json, next_due_at, updated_at)
       VALUES (?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT(workflow_id, node_id) DO UPDATE SET kind = excluded.kind, timezone = excluded.timezone,
         schedule_json = excluded.schedule_json, next_due_at = excluded.next_due_at, updated_at = excluded.updated_at`,
    );
    for (const [nodeId, { node, kind }] of desired) {
      const timezone = nodeTimezone(node);
      const scheduleJson = kind === "schedule" && node.schedule ? JSON.stringify(node.schedule) : null;
      const before = previous.get(nodeId);
      if (before?.kind === kind && before.schedule_json === scheduleJson && before.timezone === timezone) continue;
      const nextDueAt = kind === "schedule" && node.schedule ? this.#nextDueAt(node.schedule, timezone, now) : null;
      upsertTrigger.run(workflowId, nodeId, kind, timezone, scheduleJson, nextDueAt, at);
    }
    db.prepare("UPDATE workflows SET strokes_json = ?, updated_at = ? WHERE workflow_id = ?").run(
      JSON.stringify(graph.strokes),
      at,
      workflowId,
    );
  }

  #revision(workflowId: string): number {
    const rust = workflowsGoToRust(this.#database);
    if (rust) {
      const revision = rust.call<number | null>("db:workflows.revision", { workflowId });
      if (revision === null) throw missing();
      return revision;
    }
    const row = databaseRow(
      this.#database.connection.prepare("SELECT graph_revision FROM workflows WHERE workflow_id = ?").get(workflowId),
    );
    if (!row) throw missing();
    return requiredNumberColumn(row, "graph_revision");
  }

  #bumpRevision(workflowId: string, now: Date): number {
    this.#database.connection
      .prepare("UPDATE workflows SET graph_revision = graph_revision + 1, updated_at = ? WHERE workflow_id = ?")
      .run(now.toISOString(), workflowId);
    return this.#revision(workflowId);
  }

  #lastVersionAt(workflowId: string): number | null {
    const row = databaseRow(
      this.#database.connection
        .prepare("SELECT MAX(created_at) AS created_at FROM workflow_versions WHERE workflow_id = ?")
        .get(workflowId),
    );
    const at = row ? optionalStringColumn(row, "created_at") : null;
    return at === null ? null : Date.parse(at);
  }

  #addVersion(workflowId: string, revision: number, kind: WorkflowVersionKind, graph: WorkflowGraph, now: Date): void {
    const db = this.#database.connection;
    db.prepare(
      `INSERT INTO workflow_versions (version_id, workflow_id, graph_revision, kind, graph_json, created_at)
       VALUES (?, ?, ?, ?, ?, ?)`,
    ).run(this.#createId(), workflowId, revision, kind, JSON.stringify(graph), now.toISOString());
    db.prepare(
      `DELETE FROM workflow_versions WHERE workflow_id = ? AND version_id NOT IN (
         SELECT version_id FROM workflow_versions WHERE workflow_id = ?
         ORDER BY created_at DESC, version_id DESC LIMIT ?
       )`,
    ).run(workflowId, workflowId, WORKFLOW_MAX_VERSIONS);
  }

  #requireDetail(workflowId: string): WorkflowDetail {
    const detail = this.detail(workflowId);
    if (!detail) throw missing();
    return detail;
  }

  #rows(op: string, params: object, sql: string, ...args: (string | number | null)[]): DynamicRecord[] {
    const rust = workflowsGoToRust(this.#database);
    return databaseRows(
      rust ? rust.call(`db:workflows.${op}`, params) : this.#database.connection.prepare(sql).all(...args),
    );
  }

  #row(op: string, params: object, sql: string, ...args: (string | number | null)[]): DynamicRecord | null {
    const rust = workflowsGoToRust(this.#database);
    return databaseRow(
      rust ? rust.call(`db:workflows.${op}`, params) : this.#database.connection.prepare(sql).get(...args),
    );
  }

  /** The rows of a graph write for Rust: what `#writeGraph` computes in TypeScript (schedules and due times). */
  #plan(graph: WorkflowGraph, now: Date): object {
    return {
      nodes: graph.nodes.map((node) => ({
        id: node.id,
        kind: node.kind,
        agentId: nodeAgentId(node),
        x: node.at.x,
        y: node.at.y,
        width: node.size?.width ?? null,
        height: node.size?.height ?? null,
        font: node.size?.font ?? null,
        locked: node.locked === true,
        fieldsJson: JSON.stringify(node.fields),
        scheduleJson: node.schedule ? JSON.stringify(node.schedule) : null,
      })),
      edges: graph.edges.map((edge) => ({
        id: edge.id,
        from: edge.from,
        to: edge.to,
        type: edge.type,
        branch: edge.branch ?? null,
      })),
      triggers: graph.nodes.flatMap((node) => {
        const kind = triggerKind(node);
        if (!kind) return [];
        const timezone = nodeTimezone(node);
        const scheduleJson = kind === "schedule" && node.schedule ? JSON.stringify(node.schedule) : null;
        const nextDueAt = kind === "schedule" && node.schedule ? this.#nextDueAt(node.schedule, timezone, now) : null;
        return [{ nodeId: node.id, kind, timezone, scheduleJson, nextDueAt }];
      }),
      strokesJson: JSON.stringify(graph.strokes),
    };
  }

  #transaction<T>(work: () => T): T {
    return workflowTransaction(this.#database, work);
  }
}

const SUMMARY_SELECT = `
  SELECT w.workflow_id, w.title, w.graph_revision, w.strokes_json, w.updated_at, w.paused,
    (SELECT COUNT(*) FROM workflow_nodes AS n
      WHERE n.workflow_id = w.workflow_id AND n.kind NOT IN ('text', 'note', 'shape')) AS steps,
    (SELECT r.status FROM workflow_runs AS r WHERE r.workflow_id = w.workflow_id
      ORDER BY r.started_at DESC, r.run_id DESC LIMIT 1) AS last_run_status,
    (SELECT COALESCE(r.ended_at, r.started_at) FROM workflow_runs AS r WHERE r.workflow_id = w.workflow_id
      ORDER BY r.started_at DESC, r.run_id DESC LIMIT 1) AS last_run_at
  FROM workflows AS w`;

function assertRunnable(graph: WorkflowGraph): void {
  const problem = workflowGraphProblem(graph);
  if (problem) throw new WorkflowStoreError({ code: "refused", message: sourceText(PROBLEM_TEXT[problem]) });
}

function assertKnownValues(graph: WorkflowGraph, saved: () => readonly WorkflowNode[]): void {
  const unknown = graph.nodes.flatMap((node) =>
    workflowUnknownFields(node.kind, node.fields).map(({ name }) => ({ node, name })),
  );
  if (unknown.length === 0) return;
  const before = saved();
  const changed = unknown.some(
    ({ node, name }) =>
      !before.some((old) => old.id === node.id && old.kind === node.kind && old.fields[name] === node.fields[name]),
  );
  if (changed) throw new WorkflowStoreError({ code: "refused", message: sourceText("error.workflow.unknownValue") });
}

function newerSteps(): WorkflowStoreError {
  return new WorkflowStoreError({ code: "refused", message: sourceText("error.workflow.newerSteps") });
}

function missing(): WorkflowStoreError {
  return new WorkflowStoreError({ code: "missing", message: sourceText("error.workflow.missing") });
}

function triggerKind(node: WorkflowNode): StoredTriggerKind | null {
  if (node.kind !== "trigger") return null;
  const value = node.fields.trigger ?? "manual";
  return isOneOf(STORED_TRIGGER_KINDS, value) ? value : null;
}

function storedGraph(json: string): WorkflowGraph {
  const graph = JSON.parse(json);
  if (!isWorkflowGraph(graph)) throw new Error("The stored workflow graph is invalid.");
  return graph;
}

function byWorkflow(rows: readonly DynamicRecord[]): Map<string, DynamicRecord[]> {
  const groups = new Map<string, DynamicRecord[]>();
  for (const row of rows) {
    const workflowId = requiredStringColumn(row, "workflow_id");
    const group = groups.get(workflowId);
    if (group) group.push(row);
    else groups.set(workflowId, [row]);
  }
  return groups;
}

interface StoredGraph {
  graph: WorkflowGraph;
  unreadable: boolean;
}

function toGraph(nodeRows: readonly DynamicRecord[], edgeRows: readonly DynamicRecord[], strokesJson: unknown) {
  const nodes: WorkflowNode[] = [];
  const readable = new Set<string>();
  let unreadable = false;
  for (const row of nodeRows) {
    const node = toNode(row);
    if (node) readable.add(node.id);
    else unreadable = true;
    const shown = node ?? placeholder(row);
    if (shown) nodes.push(shown);
  }
  const edges = edgeRows.flatMap((row) => {
    const edge = toEdge(row);
    if (edge && readable.has(edge.from) && readable.has(edge.to)) return [edge];
    unreadable = true;
    return [];
  });
  const graph = { nodes, edges, strokes: readJson(strokesJson, Array.isArray) };
  if (isWorkflowGraph(graph)) return { graph, unreadable } satisfies StoredGraph;
  const bare = { nodes, edges, strokes: [] };
  return {
    graph: isWorkflowGraph(bare) ? bare : { nodes: [], edges: [], strokes: [] },
    unreadable: true,
  } satisfies StoredGraph;
}

function readJson<T>(text: unknown, valid: (value: unknown) => value is T): T | null {
  if (typeof text !== "string") return null;
  try {
    const value = JSON.parse(text);
    return valid(value) ? value : null;
  } catch {
    return null;
  }
}

function placeholder(row: DynamicRecord): WorkflowNode | null {
  const x = Number(row.x);
  const y = Number(row.y);
  const node = {
    id: row.node_id,
    kind: "note",
    at: Number.isFinite(x) && Number.isFinite(y) ? { x, y } : { x: 0, y: 0 },
    locked: true,
    fields: {},
  };
  return isWorkflowNode(node) ? node : null;
}

function optionalNumber(row: DynamicRecord, key: string): number | undefined {
  const value = row[key];
  return value === null || value === undefined ? undefined : Number(value);
}

function toNode(row: DynamicRecord): WorkflowNode | null {
  const width = optionalNumber(row, "width");
  const height = optionalNumber(row, "height");
  const font = optionalNumber(row, "font");
  const schedule = row.schedule_json;
  const node = {
    id: row.node_id,
    kind: row.kind,
    at: { x: Number(row.x), y: Number(row.y) },
    ...(width === undefined && height === undefined && font === undefined
      ? {}
      : {
          size: {
            ...(width === undefined ? {} : { width }),
            ...(height === undefined ? {} : { height }),
            ...(font === undefined ? {} : { font }),
          },
        }),
    ...(row.locked === 1 ? { locked: true } : {}),
    fields: readJson(row.fields_json, isDynamicRecord),
    ...(schedule === null || schedule === undefined ? {} : { schedule: readJson(schedule, isRoutineSchedule) }),
  };
  return isWorkflowNode(node) ? node : null;
}

function toEdge(row: DynamicRecord): WorkflowEdge | null {
  const branch = row.branch;
  const edge = {
    id: row.edge_id,
    from: row.from_node_id,
    to: row.to_node_id,
    type: row.port_type,
    ...(branch === null || branch === undefined ? {} : { branch }),
  };
  return isWorkflowEdge(edge) ? edge : null;
}

function toSummary(row: DynamicRecord): WorkflowSummary {
  const status = row.last_run_status;
  const at = optionalStringColumn(row, "last_run_at");
  return {
    id: requiredStringColumn(row, "workflow_id"),
    title: requiredStringColumn(row, "title"),
    steps: requiredNumberColumn(row, "steps"),
    updatedAt: requiredStringColumn(row, "updated_at"),
    lastRun: isOneOf(WORKFLOW_RUN_STATUSES, status) && at !== null ? { status, at } : null,
    ...(requiredNumberColumn(row, "paused") === 1 ? { paused: true } : {}),
  };
}

function toVersion(row: DynamicRecord): WorkflowVersion {
  return {
    id: requiredStringColumn(row, "version_id"),
    at: requiredStringColumn(row, "created_at"),
    kind: checkedColumn(row, "kind", WORKFLOW_VERSION_KINDS),
    revision: requiredNumberColumn(row, "graph_revision"),
  };
}
