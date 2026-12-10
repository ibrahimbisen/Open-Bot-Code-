// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON lines from the Rust probe; callers name the shape.
import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { RustBridgeRpcError, type RustEventListener } from "../client";
import { onJsonLines } from "../json-lines";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..", "..");
const probeName = process.platform === "win32" ? "services-probe.exe" : "services-probe";

/**
 * The `services-probe` binary of crate codebot-services (`cargo build -p codebot-services --bin services-probe`):
 * CODEBOT_SERVICES_PROBE_BIN, else the debug build in CARGO_TARGET_DIR or in `target/`. Undefined when not built.
 */
export const servicesProbeBinary = [
  process.env.CODEBOT_SERVICES_PROBE_BIN,
  process.env.CARGO_TARGET_DIR ? join(process.env.CARGO_TARGET_DIR, "debug", probeName) : undefined,
  join(root, "target", "debug", probeName),
].find((candidate): candidate is string => Boolean(candidate && existsSync(candidate)));

/**
 * Runs `services:*` methods in the probe, one JSON line per request and reply, like the core connection does. A
 * failed call rejects with `RustBridgeRpcError`, as from the core connection. Event lines go to `onEvent` listeners.
 */
export class ServicesProbe {
  readonly #child: ChildProcessWithoutNullStreams;
  readonly #pending = new Map<number, { resolve: (value: unknown) => void; reject: (error: Error) => void }>();
  readonly #listeners = new Set<RustEventListener>();
  #nextId = 1;

  /** `env` changes this process's environment for the probe (undefined removes a variable). */
  constructor(binary: string, env: Record<string, string | undefined> = {}) {
    const childEnv: NodeJS.ProcessEnv = { ...process.env, ...env };
    for (const [name, value] of Object.entries(env)) if (value === undefined) delete childEnv[name];
    this.#child = spawn(binary, [], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true, env: childEnv });
    this.#child.stderr.resume();
    // Lines end at "\n" only, like the core connection (node:readline would also end one at U+2028/U+2029).
    onJsonLines(this.#child.stdout, (line) => {
      const reply = JSON.parse(line);
      if (typeof reply.event === "string") {
        for (const listener of this.#listeners) listener(reply.event, reply.payload);
        return;
      }
      const pending = this.#pending.get(reply.id);
      if (!pending) return;
      this.#pending.delete(reply.id);
      if (reply.error) pending.reject(new RustBridgeRpcError(reply.error.code, reply.error.message));
      else pending.resolve(reply.result);
    });
  }

  request<T = unknown>(method: string, params?: unknown): Promise<T> {
    const id = this.#nextId++;
    return new Promise<T>((resolve, reject) => {
      this.#pending.set(id, { resolve: resolve as (value: unknown) => void, reject });
      this.#child.stdin.write(`${JSON.stringify({ id, method, params: params ?? null })}\n`);
    });
  }

  /** Like `RustBridgeClient.onEvent`: gives the function that removes the listener. */
  onEvent(listener: RustEventListener): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  stop(): void {
    this.#child.kill();
  }
}
