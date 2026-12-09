// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust helper; the typed wrappers name the shape the fixtures pin.
// biome-ignore-all lint/plugin: the request method is generic JSON in and out, like RustBridgeClient.request.
import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { StringDecoder } from "node:string_decoder";
import type {
  ProjectFolderRefusal,
  ProjectRuntime,
  ProjectSummary,
  WorkflowBranch,
  WorkflowFields,
  WorkflowNodeKind,
  WorkflowStepSource,
} from "@codebot/contracts/ipc";
import type { ProjectRecordChange } from "../../backend/projects/project-store";

/** Off by default. Set CODEBOT_RUST_WORKFLOWS=1 to use the Rust schedule, node-rule, webhook and project-rule code (crate codebot-workflows). */
export function rustWorkflowsEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_WORKFLOWS?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}

export function resolveWorkflowsProbeBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.CODEBOT_WORKFLOWS_PROBE_BIN) return env.CODEBOT_WORKFLOWS_PROBE_BIN;
  const name = process.platform === "win32" ? "workflows-probe.exe" : "workflows-probe";
  const resources = (process as { resourcesPath?: string }).resourcesPath;
  const candidates = [
    ...(resources ? [join(resources, "bin", name)] : []),
    ...(env.CARGO_TARGET_DIR
      ? [join(env.CARGO_TARGET_DIR, "release", name), join(env.CARGO_TARGET_DIR, "debug", name)]
      : []),
    join(process.cwd(), "target", "release", name),
    join(process.cwd(), "target", "debug", name),
  ];
  return candidates.find((candidate) => existsSync(candidate)) ?? candidates[0] ?? name;
}

export class RustWorkflowsError extends Error {
  constructor(
    readonly code: number,
    message: string,
  ) {
    super(message);
  }
}

interface Pending {
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
}

/**
 * Long-lived `workflows-probe` child. Same request and reply shapes as the fixtures in
 * `crates/workflows/tests/fixtures`. Once the methods are registered in `codebot-core`,
 * `RustBridgeClient.request` replaces this class.
 */
export class RustWorkflowsClient {
  readonly #child: ChildProcessWithoutNullStreams;
  readonly #pending = new Map<number, Pending>();
  #nextId = 1;
  #closed = false;

  constructor(binary = resolveWorkflowsProbeBinary()) {
    this.#child = spawn(binary, [], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    this.#child.stdin.on("error", () => {});
    this.#child.stderr.resume();
    // Lines end at "\n" only: node:readline would also end one at U+2028 and U+2029, which serde_json writes raw
    // inside strings, and the two halves would not parse (the request would never settle).
    const decoder = new StringDecoder("utf8");
    let buffer = "";
    this.#child.stdout.on("data", (chunk: Buffer) => {
      buffer += decoder.write(chunk);
      let newline = buffer.indexOf("\n");
      while (newline >= 0) {
        const line = buffer.slice(0, newline);
        buffer = buffer.slice(newline + 1);
        if (line.trim()) this.#onLine(line);
        newline = buffer.indexOf("\n");
      }
    });
    const fail = () => {
      this.#closed = true;
      for (const [, pending] of this.#pending) pending.reject(new Error("The workflows helper stopped."));
      this.#pending.clear();
    };
    this.#child.once("exit", fail);
    this.#child.once("error", fail);
  }

  request(method: `workflows:${string}`, params: unknown): Promise<unknown> {
    if (this.#closed) return Promise.reject(new Error("The workflows helper is not running."));
    const id = this.#nextId++;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { resolve, reject });
      this.#child.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
    });
  }

  stop(): void {
    this.#closed = true;
    this.#child.kill();
  }

  #onLine(line: string): void {
    let message: { id?: number; result?: unknown; error?: { code: number; message: string } };
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    const pending = message.id === undefined ? undefined : this.#pending.get(message.id);
    if (!pending || message.id === undefined) return;
    this.#pending.delete(message.id);
    if (message.error) pending.reject(new RustWorkflowsError(message.error.code, message.error.message));
    else pending.resolve(message.result);
  }
}

/**
 * Anything that sends `workflows:*` requests: the shared Rust core connection (`getRustBridge()`, the
 * `RustBridgeClient`; `codebot-core` registers the names from `codebot_workflows::dispatch::METHODS`) or the
 * `RustWorkflowsClient` probe child. A failed call rejects with the client's own error type.
 */
export type WorkflowsRpc = {
  request(method: `workflows:${string}`, params: unknown): Promise<unknown>;
};

/** A step row the plan adds (`runs.addStep` input of `workflows.ts` `advance`). */
export interface RustPlanStepInput {
  workflowId: string;
  runId: string;
  nodeId: string;
  kind: WorkflowNodeKind;
  requestId: string;
  agentId: string | null;
  status: "running" | "skipped";
  input: string;
  settings?: WorkflowFields | null;
  sources?: readonly WorkflowStepSource[] | null;
}

/** How a step ended (`runs.settleStep` end). */
export interface RustPlanStepEnd {
  status: "done" | "failed" | "stopped";
  output?: string | null;
  branch?: WorkflowBranch | null;
  error?: string | null;
}

export type RustRunPlanOp =
  /** `stepId`: the id the plan gave the row; `sources[].stepId` of later rows in the same plan name it. */
  | { op: "addStep"; stepId: string; input: RustPlanStepInput }
  | { op: "settleStep"; requestId: string; end: RustPlanStepEnd }
  | { op: "awaitApproval"; requestId: string };

export interface RustRunPlan {
  /** Set only when the Rust engine could not plan the run (the reason, for the log): run the pass in TypeScript. */
  declined: string | null;
  status: "running" | "approval" | "stopping" | "done" | "failed" | "stopped" | null;
  changed: boolean;
  ops: RustRunPlanOp[];
  dispatches: Array<{
    requestId: string;
    nodeId: string;
    kind: WorkflowNodeKind;
    agentId: string | null;
    input: string;
  }>;
  notices: Array<{ kind: "approval" | "output"; workflowId: string; workflowTitle: string; text: string }>;
  ended: {
    runId: string;
    status: "done" | "failed" | "stopped";
    source: string;
    startedAt: string;
    endedAtMs: number;
    stepKinds: WorkflowNodeKind[];
  } | null;
}

let sharedRpc: (() => WorkflowsRpc | undefined) | null = null;

/**
 * Give the app's workflow and project services a connection for `workflows:*`: the connection, or a getter of it, e.g.
 * `useRustWorkflows(getRustBridge)` at app start (the core connection may start later; until then the getter gives
 * `undefined` and the TypeScript code runs). `null` takes it away. The services use it only while
 * `CODEBOT_RUST_WORKFLOWS` is on.
 */
export function useRustWorkflows(client: WorkflowsRpc | (() => WorkflowsRpc | undefined) | null): void {
  sharedRpc = client === null ? null : typeof client === "function" ? client : () => client;
}

/** The connection given with `useRustWorkflows`, when `CODEBOT_RUST_WORKFLOWS` is on and it is there; otherwise `null`. */
export function sharedWorkflowsRpc(env: NodeJS.ProcessEnv = process.env): WorkflowsRpc | null {
  return rustWorkflowsEnabled(env) ? (sharedRpc?.() ?? null) : null;
}

export interface RustInstant {
  ms: number;
  iso: string;
}

/**
 * Typed wrappers. All are async (a pipe round trip), while the TS functions they replace are synchronous and run
 * inside SQLite transactions (`routine-store.ts`). Switch them only together with the code that calls them.
 */
export function workflowsApi(client: WorkflowsRpc) {
  return {
    validateSchedule: (schedule: unknown, timezone: string, stored = false) =>
      client.request("workflows:schedule.validate", { schedule, timezone, stored }) as Promise<null>,
    nextOccurrence: (schedule: unknown, timezone: string, after: Date) =>
      client.request("workflows:schedule.next", {
        schedule,
        timezone,
        afterMs: after.getTime(),
      }) as Promise<RustInstant>,
    collapseMissed: (schedule: unknown, timezone: string, from: Date, now: Date) =>
      client.request("workflows:schedule.collapse", {
        schedule,
        timezone,
        fromMs: from.getTime(),
        nowMs: now.getTime(),
      }) as Promise<{ scheduledForMs: number; nextRunAtMs: number }>,
    onceInstant: (date: string, time: string, timezone: string) =>
      client.request("workflows:schedule.once", { date, time, timezone }) as Promise<RustInstant>,
    normalizeSchedule: (schedule: unknown, now: Date) =>
      client.request("workflows:schedule.normalize", { schedule, nowMs: now.getTime() }),
    unknownNodeFields: (kind: string, fields: Record<string, unknown>) =>
      client.request("workflows:nodes.unknownFields", { kind, fields }) as Promise<
        { name: string; values: string[] }[]
      >,
    nodeNeedsAdmin: (kind: string, fields: Record<string, unknown>) =>
      client.request("workflows:nodes.needsAdmin", { kind, fields }) as Promise<boolean>,
    verifyWebhook: (input: {
      format: "native" | "standard";
      secret: string;
      timestamp: string;
      deliveryId: string;
      body: Uint8Array;
      nowMs: number;
      signature: string;
    }) =>
      client.request("workflows:webhook.verify", {
        format: input.format,
        secret: input.secret,
        timestamp: input.timestamp,
        deliveryId: input.deliveryId,
        bodyBase64: Buffer.from(input.body).toString("base64"),
        nowMs: input.nowMs,
        signature: input.signature,
      }) as Promise<true>,
    signWebhook: (secret: string, timestamp: string, deliveryId: string, body: Uint8Array) =>
      client.request("workflows:webhook.sign", {
        secret,
        timestamp,
        deliveryId,
        bodyBase64: Buffer.from(body).toString("base64"),
      }) as Promise<string>,
    receiptCutoff: (receivedAt: string) =>
      client.request("workflows:webhook.receiptCutoff", { receivedAt }) as Promise<string>,
    folderInside: (root: string, path: string) =>
      client.request("workflows:project.folderInside", { root, path }) as Promise<boolean>,
    /**
     * One `advance` pass of a run (`workflows.ts`), planned in Rust. Pass the run and its steps as the store returns them.
     * Apply `ops` in order to the run store (a step is named by its `requestId`), start the `dispatches` (agent, model,
     * image and channel steps), show the `notices`, and report `ended` when set. Answer fields, `{{templates}}` and
     * checks are planned too (`answers.rs`). `declined` is set only when Rust could not plan the run.
     */
    planRun: (input: { run: unknown; steps: readonly unknown[]; workflowTitle: string; timezone: string; now: Date }) =>
      client.request("workflows:engine.plan", {
        run: input.run,
        steps: input.steps,
        workflowTitle: input.workflowTitle,
        timezone: input.timezone,
        nowMs: input.now.getTime(),
      }) as Promise<RustRunPlan>,
    /**
     * The rules of `project-service.ts` as plans (`project_service.rs`). Each method takes the project record as the store
     * holds it and answers with the change for the record and the effects for the agent service (`create`, `setAccess`,
     * `delete`). A refusal is `{ failure: { key, message } }`: throw `new Error(failure.message)`. The folder checks run
     * on the disk, with the protected folders of `agent-folders.ts` (`userData` and the shared root of the agents).
     */
    projectService: projectServiceApi(client),
    planProjectCopy: (template: string[], existing: string[]) =>
      client.request("workflows:project.planCopy", { template, existing }) as Promise<{
        copy: string[];
        skipExisting: string[];
        rejected: string[];
      }>,
  };
}

export interface RustProjectFailure {
  failure: { key: string; message: string };
}

export type RustProjectEffect =
  | { kind: "deleteAgent"; agentId: string }
  | { kind: "setAccess"; agentId: string; access: "full" | "workspace" };

export interface RustProjectDisk {
  userData: string;
  sharedRoot: string;
  roots?: readonly string[];
}

type ProjectRequestClient = { request: (method: `workflows:${string}`, params: unknown) => Promise<unknown> };

/** The agent a project plan makes (`#addAgent` of `project-service.ts`). */
export interface RustProjectAgentSeed {
  projectId: string;
  name: string;
  role: string;
  runtime: ProjectRuntime | null;
  access: "full" | "workspace";
  instructions: string | null;
}

export type RustProjectFolderPlan =
  | { outcome: "added"; path: string; replaced: string[]; change: ProjectRecordChange }
  | { outcome: "removed"; path: string; change: ProjectRecordChange | null }
  | { outcome: "covered"; path: string; folder: string; change: null }
  | { outcome: "refused"; path: string; refusal: ProjectFolderRefusal; change: null };

function projectServiceApi(client: ProjectRequestClient) {
  const ask = <Result>(method: string, disk: RustProjectDisk, params: Record<string, unknown>) =>
    client.request(`workflows:projectService.${method}`, { ...disk, ...params }) as Promise<
      Result | RustProjectFailure
    >;
  return {
    checkFolder: (disk: RustProjectDisk, path: string) =>
      ask<{ outcome: "chosen"; path: string } | { outcome: "refused"; path: string; refusal: "missing" | "protected" }>(
        "checkFolder",
        disk,
        { path },
      ),
    planCreate: (
      disk: RustProjectDisk,
      input: { input: unknown; ownerId: string | null; projectId: string; nowIso: string; projectCount: number },
    ) => ask<{ record: ProjectSummary; agents: RustProjectAgentSeed[] }>("planCreate", disk, { ...input }),
    planCreateAgent: (disk: RustProjectDisk, project: unknown, input: unknown) =>
      ask<RustProjectAgentSeed>("planCreateAgent", disk, { project, input }),
    planUpdate: (disk: RustProjectDisk, project: unknown, input: unknown) =>
      ask<{ change: ProjectRecordChange; agentAccess: "full" | "workspace" | null }>("planUpdate", disk, {
        project,
        input,
      }),
    planArchive: (disk: RustProjectDisk, project: unknown, archive: boolean, nowIso: string) =>
      ask<{ change: ProjectRecordChange | null }>("planArchive", disk, { project, archive, nowIso }),
    planDelete: (disk: RustProjectDisk, project: unknown, createdAgentIds: readonly string[]) =>
      ask<{ effects: RustProjectEffect[]; forgetChatsOf: string[]; notifyAgents: string[] }>("planDelete", disk, {
        project,
        createdAgentIds,
      }),
    planFolder: (disk: RustProjectDisk, project: unknown, add: boolean, path: string) =>
      ask<RustProjectFolderPlan>("planFolder", disk, { project, add, path }),
    planWorkspace: (disk: RustProjectDisk, project: unknown, agentId: string, path: string | null) =>
      ask<{ change: ProjectRecordChange }>("planWorkspace", disk, { project, agentId, path }),
    planRemoveAgent: (disk: RustProjectDisk, project: unknown, agentId: string, createdHere: boolean) =>
      ask<{
        change: ProjectRecordChange;
        effects: RustProjectEffect[];
        forgetChatsOf: string[];
        notifyAgents: string[];
      }>("planRemoveAgent", disk, { project, agentId, createdHere }),
    planAddAgent: (disk: RustProjectDisk, project: unknown, source: unknown, agentId: string) =>
      ask<
        | { already: true }
        | {
            already: false;
            change: ProjectRecordChange;
            sourceChange: { projectId: string; change: ProjectRecordChange } | null;
            effects: RustProjectEffect[];
          }
      >("planAddAgent", disk, { project, source, agentId }),
  };
}

/** A refusal of a project plan (`{ failure: { key, message } }`), told from a plan. */
export function isRustProjectFailure(answer: unknown): answer is RustProjectFailure {
  return typeof answer === "object" && answer !== null && "failure" in answer;
}
