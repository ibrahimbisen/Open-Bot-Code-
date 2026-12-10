// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON lines from the Rust catalog helper; callers name the shape.
// biome-ignore-all lint/plugin: the request method is generic JSON in and out.
import { existsSync } from "node:fs";
import { Worker } from "node:worker_threads";
import { RustBridgeBusyError, RustBridgeRpcError, RustBridgeTimeoutError, RustBridgeUnavailableError } from "./client";
import { JSON_LINES_WORKER_SOURCE } from "./json-lines";

const BUFFER_BYTES = 16 * 1024 * 1024;
const HEADER_BYTES = 16;
const TOO_LARGE = "The catalog reply is too large.";
const STARTING = 0;
const READY = 1;
const STOPPED = 2;

const WORKER_SOURCE = `
const { parentPort, workerData } = require("node:worker_threads");
const { spawn } = require("node:child_process");
// Lines end at "\\n" only (node:readline would also end one at U+2028/U+2029, which serde_json writes raw).
${JSON_LINES_WORKER_SOURCE}
const control = new Int32Array(workerData.shared, 0, 3);
const data = new Uint8Array(workerData.shared, ${HEADER_BYTES});
function setState(state) {
  Atomics.store(control, 2, state);
  Atomics.notify(control, 2);
}
function reply(text) {
  let bytes = Buffer.from(text);
  if (bytes.length > data.length) {
    bytes = Buffer.from(JSON.stringify({ unavailable: ${JSON.stringify(TOO_LARGE)} }));
  }
  data.set(bytes);
  Atomics.store(control, 1, bytes.length);
  Atomics.store(control, 0, 1);
  Atomics.notify(control, 0);
}
let waiting = null;
let dead = null;
const child = spawn(workerData.binary, [], { stdio: ["pipe", "pipe", "ignore"], windowsHide: true, env: process.env });
child.stdin.on("error", () => {});
onJsonLines(child.stdout, (line) => {
  let message;
  try { message = JSON.parse(line); } catch { return; }
  if (message.event === "$/ready") { if (!dead) setState(${READY}); return; }
  if (message.id === undefined || message.id === null || message.id !== waiting) return;
  waiting = null;
  reply(line);
});
const fail = (why) => () => {
  dead = why;
  setState(${STOPPED});
  if (waiting !== null) { waiting = null; reply(JSON.stringify({ unavailable: why })); }
};
child.once("exit", fail("The catalog helper stopped."));
child.once("error", fail("The catalog helper could not start."));
parentPort.on("message", (message) => {
  if (message.stop) { child.stdin.end(); child.kill(); process.exit(0); }
  if (dead) { reply(JSON.stringify({ unavailable: dead })); return; }
  waiting = message.id;
  child.stdin.write(JSON.stringify(message) + "\\n");
});
`;

export interface SyncCatalog {
  call(method: string, params: unknown): unknown;
  ready(timeoutMs: number): Promise<boolean>;
  close(): void;
}

export interface SyncCatalogOptions {
  binary: string;
  timeoutMs?: number;
}

export function createSyncCatalog(options: SyncCatalogOptions): SyncCatalog {
  const shared = new SharedArrayBuffer(HEADER_BYTES + BUFFER_BYTES);
  const control = new Int32Array(shared, 0, 3);
  const data = new Uint8Array(shared, HEADER_BYTES);
  const worker = new Worker(WORKER_SOURCE, {
    eval: true,
    execArgv: [],
    workerData: { shared, binary: options.binary },
  });
  worker.unref();
  const stopped = () => {
    Atomics.store(control, 2, STOPPED);
    Atomics.notify(control, 2);
  };
  worker.on("error", stopped);
  worker.once("exit", stopped);
  const timeoutMs = options.timeoutMs ?? 60_000;
  let nextId = 1;
  let closed = false;
  const close = () => {
    if (closed) return;
    closed = true;
    worker.postMessage({ stop: true });
  };
  return {
    call(method, params) {
      if (closed) throw new RustBridgeUnavailableError("The catalog helper is closed.");
      const state = Atomics.load(control, 2);
      if (state === STARTING) throw new RustBridgeBusyError("The catalog helper is starting.");
      if (state !== READY) {
        close();
        throw new RustBridgeUnavailableError("The catalog helper stopped.");
      }
      Atomics.store(control, 0, 0);
      worker.postMessage({ id: nextId++, method, params: params ?? null });
      if (Atomics.wait(control, 0, 0, timeoutMs) === "timed-out") {
        close();
        throw new RustBridgeTimeoutError(`${method} took longer than ${timeoutMs} ms.`);
      }
      const reply = JSON.parse(Buffer.from(data.subarray(0, Atomics.load(control, 1))).toString("utf8")) as {
        result?: unknown;
        error?: { code: number; message: string; data?: unknown };
        unavailable?: string;
      };
      if (reply.unavailable !== undefined) {
        if (reply.unavailable !== TOO_LARGE) close();
        throw new RustBridgeUnavailableError(reply.unavailable);
      }
      if (reply.error) throw new RustBridgeRpcError(reply.error.code, reply.error.message, reply.error.data);
      return reply.result;
    },
    async ready(timeoutMs) {
      const deadline = Date.now() + timeoutMs;
      while (!closed && Atomics.load(control, 2) === STARTING && Date.now() < deadline)
        await new Promise((done) => setTimeout(done, 10));
      return !closed && Atomics.load(control, 2) === READY;
    },
    close,
  };
}

const MAX_HELPER_FAILURES = 3;
const MISSING_RETRY_MS = 30_000;
let sharedSync: SyncCatalog | null = null;
let helperFailures = 0;
let missingUntil = 0;

export function sharedSyncCatalog(binary: () => string): SyncCatalog | null {
  if (sharedSync) return sharedSync;
  if (helperFailures >= MAX_HELPER_FAILURES || Date.now() < missingUntil) return null;
  const path = binary();
  if (!existsSync(path)) {
    missingUntil = Date.now() + MISSING_RETRY_MS;
    return null;
  }
  const created = createSyncCatalog({ binary: path });
  const forget = () => {
    if (sharedSync === wrapped) sharedSync = null;
  };
  const wrapped: SyncCatalog = {
    call(method, params) {
      try {
        return created.call(method, params);
      } catch (error) {
        if (error instanceof RustBridgeTimeoutError) {
          helperFailures = MAX_HELPER_FAILURES;
          forget();
        } else if (error instanceof RustBridgeUnavailableError && error.message !== TOO_LARGE) {
          helperFailures += 1;
          forget();
        }
        throw error;
      }
    },
    ready: (timeoutMs) => created.ready(timeoutMs),
    close() {
      forget();
      created.close();
    },
  };
  sharedSync = wrapped;
  return wrapped;
}

export function closeSharedSyncCatalog(): void {
  sharedSync?.close();
  sharedSync = null;
  helperFailures = 0;
  missingUntil = 0;
}
