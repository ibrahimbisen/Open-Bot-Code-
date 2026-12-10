// @vitest-environment node
// The worker start and the time-out rules of the synchronous database bridge (db-sync.ts), with stand-in helpers
// (POSIX Node scripts) and, for a worker that never runs, a fake Worker. The real helper is covered by the routing and
// QA tests.
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, describe, expect, it, vi } from "vitest";
import { createSyncRustDb, HELPER_TIMED_OUT, WORKER_NOT_STARTED } from "./db-sync";

const workers = vi.hoisted(() => {
  const options: unknown[] = [];
  return { options, fake: false };
});
vi.mock("node:worker_threads", async (importOriginal) => {
  const original = await importOriginal<typeof import("node:worker_threads")>();
  class RecordingWorker extends original.Worker {
    constructor(source: string | URL, options?: import("node:worker_threads").WorkerOptions) {
      workers.options.push(options);
      // A worker that never runs its code (what a worker that waits for a debugger looks like from outside).
      super(workers.fake ? "setInterval(() => {}, 1 << 30);" : source, options);
    }
  }
  return { ...original, Worker: RecordingWorker };
});

const dirs: string[] = [];
afterAll(() => {
  for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
});

/** A stand-in helper: answers `{echo: method, pid}` after `params.delayMs`, records each start in `starts.txt`. */
function standIn(): { script: string; starts: () => number } {
  const dir = mkdtempSync(join(tmpdir(), "obc-db-sync-"));
  dirs.push(dir);
  const script = join(dir, "helper.js");
  const starts = join(dir, "starts.txt");
  writeFileSync(
    script,
    `#!${process.execPath}
require("node:fs").appendFileSync(${JSON.stringify(starts)}, "x");
let pending = "";
process.stdin.on("data", (chunk) => {
  pending += chunk;
  let at;
  while ((at = pending.indexOf("\\n")) !== -1) {
    const request = JSON.parse(pending.slice(0, at));
    pending = pending.slice(at + 1);
    const reply = JSON.stringify({ id: request.id, ok: { echo: request.method, text: request.params?.text ?? null } });
    setTimeout(() => process.stdout.write(reply + "\\n"), request.params?.delayMs ?? 0);
  }
});
`,
  );
  chmodSync(script, 0o755);
  return { script, starts: () => readFileSync(starts, "utf8").length };
}

describe.skipIf(process.platform === "win32")("db-sync worker and time-outs", () => {
  it("starts its worker without the app's flags (a debugger flag would keep it waiting)", () => {
    const { script } = standIn();
    const db = createSyncRustDb({ binary: script, timeoutMs: 5_000 });
    try {
      expect(workers.options.at(-1)).toMatchObject({ execArgv: [] });
      expect(db.call("ping")).toEqual({ echo: "ping", text: null });
    } finally {
      db.close();
    }
  });

  it("reads a reply that holds U+2028 or U+2029 as one line", async () => {
    const { script } = standIn();
    const db = createSyncRustDb({ binary: script, timeoutMs: 5_000 });
    try {
      expect(db.call("x", { text: "a b c" })).toEqual({ echo: "x", text: "a b c" });
      expect(await db.callAsync("y", { text: " " })).toEqual({ echo: "y", text: " " });
    } finally {
      db.close();
    }
  });

  it("a call that times out stops that helper; the next call gets a new one; a second time-out stops for good", () => {
    const { script, starts } = standIn();
    let gone = 0;
    const db = createSyncRustDb({ binary: script, timeoutMs: 1_000, onGone: () => (gone += 1) });
    try {
      expect(() => db.call("slow", { delayMs: 3_000 })).toThrow("The database helper did not answer slow in 1000 ms.");
      // A new helper answers (not the late reply of the old one).
      expect(db.call("fast")).toEqual({ echo: "fast", text: null });
      expect(starts()).toBe(2);
      expect(() => db.call("slow", { delayMs: 3_000 })).toThrow("did not answer slow in 1000 ms.");
      expect(gone).toBe(1);
      // From now on nothing waits: the call fails at once.
      const started = Date.now();
      expect(() => db.call("fast")).toThrow(HELPER_TIMED_OUT);
      expect(Date.now() - started).toBeLessThan(200);
    } finally {
      db.close();
    }
  });

  it("callAsync waits without blocking the thread", async () => {
    const { script } = standIn();
    const db = createSyncRustDb({ binary: script, timeoutMs: 5_000 });
    try {
      let ticks = 0;
      const timer = setInterval(() => (ticks += 1), 10);
      const reply = await db.callAsync("init", { delayMs: 300 });
      clearInterval(timer);
      expect(reply).toEqual({ echo: "init", text: null });
      expect(ticks).toBeGreaterThan(5);
    } finally {
      db.close();
    }
  });

  it("a sync call made while callAsync waits leaves the async reply for it", async () => {
    const { script } = standIn();
    const db = createSyncRustDb({ binary: script, timeoutMs: 5_000 });
    try {
      // The worker runs, so callAsync sends its request at once (before its first await).
      db.call("ping");
      const init = db.callAsync("init", { delayMs: 200 });
      // Blocks past the time the async reply arrives, and takes both replies off the port.
      expect(db.call("read", { delayMs: 400 })).toEqual({ echo: "read", text: null });
      expect(await init).toEqual({ echo: "init", text: null });
    } finally {
      db.close();
    }
  });

  it("a worker that never runs fails the calls instead of holding up the thread", async () => {
    workers.fake = true;
    try {
      const { script } = standIn();
      // Async (start-up): the thread keeps running meanwhile, then the call fails.
      const first = createSyncRustDb({ binary: script });
      let ticks = 0;
      const timer = setInterval(() => (ticks += 1), 50);
      await expect(first.callAsync("db:init")).rejects.toThrow(WORKER_NOT_STARTED);
      clearInterval(timer);
      expect(ticks).toBeGreaterThan(20);
      first.close();
      // Sync: one bounded wait (5 s, not the 60 s call time-out), then every call fails at once.
      const second = createSyncRustDb({ binary: script });
      const started = Date.now();
      expect(() => second.call("db:memory.list")).toThrow(WORKER_NOT_STARTED);
      expect(Date.now() - started).toBeLessThan(7_000);
      const again = Date.now();
      expect(() => second.call("db:memory.list")).toThrow(WORKER_NOT_STARTED);
      expect(Date.now() - again).toBeLessThan(200);
      second.close();
    } finally {
      workers.fake = false;
    }
  }, 20_000);
});
