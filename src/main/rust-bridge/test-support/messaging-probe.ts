// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON lines from the Rust probe; callers name the shape.
import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { RustBridgeRpcError, type RustBridgeStatus, type RustEventListener } from "../client";
import { onJsonLines } from "../json-lines";
import type { DirectBridge } from "../messaging-proxy";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..", "..");
const probeName = process.platform === "win32" ? "messaging-probe.exe" : "messaging-probe";

/**
 * The `messaging-probe` binary of crate codebot-messaging (`cargo build -p codebot-messaging --bin messaging-probe`):
 * CODEBOT_MESSAGING_PROBE_BIN, else the debug build in CARGO_TARGET_DIR or in `target/`. Undefined when not built.
 */
export const messagingProbeBinary = [
  process.env.CODEBOT_MESSAGING_PROBE_BIN,
  process.env.CARGO_TARGET_DIR ? join(process.env.CARGO_TARGET_DIR, "debug", probeName) : undefined,
  join(root, "target", "debug", probeName),
].find((candidate): candidate is string => Boolean(candidate && existsSync(candidate)));

/**
 * The `messaging:*` methods of the Rust core in a child process, as the core connection gives them to the app
 * (`DirectBridge`): one JSON line per request and reply, the host's events as `{event, payload}` lines. A failed call
 * rejects with `RustBridgeRpcError` (with its data). The probe does not restart: `onStatus` never calls.
 */
export class MessagingProbe implements DirectBridge {
  readonly #child: ChildProcessWithoutNullStreams;
  readonly #pending = new Map<number, { resolve: (value: unknown) => void; reject: (error: Error) => void }>();
  readonly #listeners = new Set<RustEventListener>();
  #nextId = 1;

  constructor(binary: string) {
    this.#child = spawn(binary, [], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    this.#child.stderr.resume();
    // Lines end at "\n" only, like the core connection (node:readline would also end one at U+2028/U+2029).
    onJsonLines(this.#child.stdout, (line) => {
      const reply = JSON.parse(line);
      if (typeof reply.event === "string") {
        for (const listener of [...this.#listeners]) listener(reply.event, reply.payload);
        return;
      }
      const pending = this.#pending.get(reply.id);
      if (!pending) return;
      this.#pending.delete(reply.id);
      if (reply.error) pending.reject(new RustBridgeRpcError(reply.error.code, reply.error.message, reply.error.data));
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

  onEvent(listener: RustEventListener): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  onStatus(_listener: (status: RustBridgeStatus) => void): () => void {
    return () => undefined;
  }

  /** Ends the probe and waits until it is gone. */
  stop(): Promise<void> {
    if (this.#child.exitCode !== null || this.#child.signalCode !== null) return Promise.resolve();
    return new Promise((resolve) => {
      this.#child.once("exit", () => resolve());
      this.#child.kill();
    });
  }
}
