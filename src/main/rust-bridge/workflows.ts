// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust helper; the typed wrappers name the shape the fixtures pin.
// biome-ignore-all lint/plugin: the request method is generic JSON in and out, like RustBridgeClient.request.
import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";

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
    createInterface({ input: this.#child.stdout }).on("line", (line) => this.#onLine(line));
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

export interface RustInstant {
  ms: number;
  iso: string;
}

/**
 * Typed wrappers. All are async (a pipe round trip), while the TS functions they replace are synchronous and run
 * inside SQLite transactions (`routine-store.ts`). Switch them only together with the code that calls them.
 */
export function workflowsApi(client: Pick<RustWorkflowsClient, "request">) {
  return {
    validateSchedule: (schedule: unknown, timezone: string, stored = false) =>
      client.request("workflows:schedule.validate", { schedule, timezone, stored }) as Promise<null>,
    nextOccurrence: (schedule: unknown, timezone: string, after: Date) =>
      client.request("workflows:schedule.next", { schedule, timezone, afterMs: after.getTime() }) as Promise<RustInstant>,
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
      client.request("workflows:nodes.unknownFields", { kind, fields }) as Promise<{ name: string; values: string[] }[]>,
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
    planProjectCopy: (template: string[], existing: string[]) =>
      client.request("workflows:project.planCopy", { template, existing }) as Promise<{
        copy: string[];
        skipExisting: string[];
        rejected: string[];
      }>,
  };
}
