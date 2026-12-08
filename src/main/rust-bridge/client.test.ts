import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import {
  RustBridgeBusyError,
  RustBridgeClient,
  RustBridgeCrashError,
  type RustBridgeOptions,
  RustBridgeRpcError,
  RustBridgeTimeoutError,
  RustBridgeUnavailableError,
} from "./client";

const fake = join(dirname(fileURLToPath(import.meta.url)), "test-support", "fake-core.mjs");
const clients: RustBridgeClient[] = [];

function make(mode: string, options: Partial<RustBridgeOptions> = {}): RustBridgeClient {
  const client = new RustBridgeClient({
    command: process.execPath,
    args: [fake, mode],
    restartBaseDelayMs: 10,
    stopGraceMs: 300,
    ...options,
  });
  clients.push(client);
  return client;
}

afterEach(async () => {
  await Promise.all(clients.splice(0).map((client) => client.stop()));
});

describe("RustBridgeClient", () => {
  it("starts, answers requests and stops", async () => {
    const client = make("normal");
    await client.start();
    expect(client.status).toBe("ready");
    expect(await client.request("echo", { a: 1 })).toEqual({ a: 1 });
    await client.stop();
    expect(client.status).toBe("stopped");
    await expect(client.request("echo", 1)).rejects.toBeInstanceOf(RustBridgeUnavailableError);
  });

  it("rejects requests before start", async () => {
    await expect(make("normal").request("echo")).rejects.toBeInstanceOf(RustBridgeUnavailableError);
  });

  it("turns an error reply into RustBridgeRpcError", async () => {
    const client = make("normal");
    await client.start();
    const error = await client.request("boom").catch((e: unknown) => e);
    expect(error).toBeInstanceOf(RustBridgeRpcError);
    expect(error).toMatchObject({ code: -32602, data: { x: 1 } });
  });

  it("delivers events", async () => {
    const client = make("normal");
    const seen: unknown[] = [];
    client.onEvent((event, payload) => seen.push([event, payload]));
    await client.start();
    expect(await client.request("emit")).toBe("emitted");
    expect(seen).toEqual([["test:event", { n: 1 }]]);
  });

  it("times out a request that gets no reply and frees its slot", async () => {
    const client = make("normal");
    await client.start();
    await expect(client.request("mute", null, { timeoutMs: 50 })).rejects.toBeInstanceOf(RustBridgeTimeoutError);
    expect(client.inflight).toBe(0);
    expect(await client.request("echo", 2)).toBe(2);
  });

  it("rejects open requests when the sidecar crashes, then restarts it", async () => {
    const client = make("normal");
    await client.start();
    const open = client.request("mute", null, { timeoutMs: 5000 });
    const crashed = client.request("crash").catch((e: unknown) => e);
    await expect(open).rejects.toBeInstanceOf(RustBridgeCrashError);
    expect(await crashed).toBeInstanceOf(RustBridgeCrashError);
    await client.start();
    expect(client.status).toBe("ready");
    expect(await client.request("echo", "again")).toBe("again");
  });

  it("gives up after too many crashes", async () => {
    const client = make("normal", { maxRestarts: 1 });
    const waitFor = (wanted: string) =>
      new Promise<void>((resolve) => {
        const off = client.onStatus((status) => {
          if (status === wanted) {
            off();
            resolve();
          }
        });
      });
    await client.start();
    const restarting = waitFor("restarting");
    void client.request("crash").catch(() => {});
    await restarting;
    await client.start();
    const failed = waitFor("failed");
    void client.request("crash").catch(() => {});
    await failed;
    expect(client.status).toBe("failed");
  });

  it("limits open requests (backpressure)", async () => {
    const client = make("normal", { maxInflight: 2 });
    await client.start();
    const a = client.request("mute", null, { timeoutMs: 200 }).catch((e: unknown) => e);
    const b = client.request("mute", null, { timeoutMs: 200 }).catch((e: unknown) => e);
    await expect(client.request("echo", 1)).rejects.toBeInstanceOf(RustBridgeBusyError);
    expect(await a).toBeInstanceOf(RustBridgeTimeoutError);
    expect(await b).toBeInstanceOf(RustBridgeTimeoutError);
    expect(await client.request("echo", 1)).toBe(1);
  });

  it("restarts the sidecar when a line is over the size limit", async () => {
    const client = make("normal", { maxFrameBytes: 1000 });
    await client.start();
    const error = await client.request("huge", null, { timeoutMs: 3000 }).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(RustBridgeCrashError);
    await client.start();
    expect(await client.request("echo", 1)).toBe(1);
  });

  it("fails start when the sidecar is not ready in time", async () => {
    const client = make("never-ready", { startTimeoutMs: 100, maxRestarts: 0 });
    await expect(client.start()).rejects.toBeInstanceOf(RustBridgeUnavailableError);
    expect(client.status).toBe("failed");
  });

  it("waits for a slow start", async () => {
    const client = make("slow-ready");
    await client.start();
    expect(client.status).toBe("ready");
  });

  it("kills a sidecar that ignores shutdown (exit watchdog)", async () => {
    const client = make("ignore-shutdown", { stopGraceMs: 150 });
    await client.start();
    const started = Date.now();
    await client.stop();
    expect(client.status).toBe("stopped");
    expect(Date.now() - started).toBeLessThan(3000);
  });

  it("aborts a request with a signal", async () => {
    const client = make("normal");
    await client.start();
    const controller = new AbortController();
    const pending = client.request("mute", null, { signal: controller.signal, timeoutMs: 5000 });
    controller.abort();
    await expect(pending).rejects.toThrow("aborted");
    expect(client.inflight).toBe(0);
  });
});
