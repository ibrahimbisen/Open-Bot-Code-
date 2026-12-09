// @vitest-environment node

import { IPC_ENDPOINTS } from "@codebot/contracts/ipc";
import { afterEach, describe, expect, it, vi } from "vitest";
import { authorizedHandler, payloadHandler } from "../ipc/define-ipc-group";
import { type RustBridgeClient, RustBridgeRpcError, RustBridgeUnavailableError } from "./client";
import { routeGroupToRust, SERVICE_ROUTED_GROUPS, startRustBridge, stopRustBridge } from "./index";

const { registrations } = vi.hoisted(() => ({
  registrations: new Map<string, (event: unknown, payload: unknown) => unknown>(),
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle(channel: string, listener: (event: unknown, payload: unknown) => unknown) {
      registrations.set(channel, listener);
    },
  },
}));

const TRUSTED = { senderFrame: { url: "codebot-app://app/index.html" } };
const UNTRUSTED = { senderFrame: { url: "https://evil.example/" } };

const requestEndpoints = Object.entries(IPC_ENDPOINTS.app).filter(([, endpoint]) => endpoint.kind === "request");
// biome-ignore lint/nursery/noUnsafeTypeAssertion: The value comes from an untyped boundary (JSON line, Electron IPC); the shape is checked by the surrounding code.
const [name, endpoint] = requestEndpoints[0] as [string, { channel: string }];
const channel = endpoint.channel;

type Request = (channel: string, payload: unknown) => Promise<unknown>;

async function bridge(request: Request): Promise<void> {
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: The value comes from an untyped boundary (JSON line, Electron IPC); the shape is checked by the surrounding code.
  const fake = { status: "ready", start: async () => {}, stop: async () => {}, request } as unknown as RustBridgeClient;
  await startRustBridge({
    env: { CODEBOT_RUST_CORE: "1", CODEBOT_RUST_GROUPS: "app", CODEBOT_RUST_CORE_BIN: "/x" },
    createClient: () => fake,
  });
}

// biome-ignore lint/plugin: Free-form JSON carrier of the IPC bridge; the concrete shapes are checked by the endpoint decoders.
function register(handlers: Record<string, unknown>) {
  const env = { CODEBOT_RUST_CORE: "1", CODEBOT_RUST_GROUPS: "app" };
  const previous = { ...process.env };
  Object.assign(process.env, env);
  try {
    const routed = routeGroupToRust("app", handlers);
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: The value comes from an untyped boundary (JSON line, Electron IPC); the shape is checked by the surrounding code.
    const bound = routed[name] as (channel: string) => void;
    bound(channel);
  } finally {
    process.env = previous;
  }
}

afterEach(async () => {
  registrations.clear();
  await stopRustBridge();
});

describe("routeGroupToRust", () => {
  it("returns the handlers unchanged when the group is not named", () => {
    const handlers = { [name]: () => {} };
    expect(routeGroupToRust("app", handlers)).toBe(handlers);
  });

  it("leaves the groups that reach Rust inside their service to that service", () => {
    expect([...SERVICE_ROUTED_GROUPS].sort()).toEqual(["explorer", "localServers", "velm"]);
    const previous = { ...process.env };
    Object.assign(process.env, { CODEBOT_RUST_CORE: "1", CODEBOT_RUST_GROUPS: "explorer,velm,localServers" });
    try {
      for (const group of SERVICE_ROUTED_GROUPS) {
        const handlers = { list: () => {} };
        expect(routeGroupToRust(group, handlers), group).toBe(handlers);
      }
    } finally {
      process.env = previous;
    }
  });

  it("runs the authorize check and decoder before Rust, and sends to Rust", async () => {
    const authorize = vi.fn();
    const decode = vi.fn((value: unknown) => value);
    const typescript = vi.fn(() => "ts");
    await bridge(async () => "rust");
    register({ [name]: authorizedHandler(authorize, decode, typescript) });
    expect(await registrations.get(channel)?.(TRUSTED, { a: 1 })).toBe("rust");
    expect(authorize).toHaveBeenCalledOnce();
    expect(decode).toHaveBeenCalledWith({ a: 1 });
    expect(typescript).not.toHaveBeenCalled();
  });

  it("does not reach Rust when authorize throws", async () => {
    const request = vi.fn(async () => "rust");
    await bridge(request);
    register({
      [name]: authorizedHandler(
        () => {
          throw new Error("denied");
        },
        (value) => value,
        () => "ts",
      ),
    });
    await expect(registrations.get(channel)?.(TRUSTED, {})).rejects.toThrow("denied");
    expect(request).not.toHaveBeenCalled();
  });

  it("rejects an untrusted sender before Rust", async () => {
    const request = vi.fn(async () => "rust");
    await bridge(request);
    register({
      [name]: payloadHandler(
        (value) => value,
        () => "ts",
      ),
    });
    // The trusted wrapper refuses before anything else runs (Electron answers a thrown error as a rejection).
    await expect(async () => registrations.get(channel)?.(UNTRUSTED, {})).rejects.toThrow("untrusted");
    expect(request).not.toHaveBeenCalled();
  });

  it("falls back to TypeScript when Rust has no such endpoint or is unavailable", async () => {
    await bridge(async () => {
      throw new RustBridgeRpcError(-32601, "No endpoint");
    });
    register({
      [name]: payloadHandler(
        (value) => value,
        () => "ts",
      ),
    });
    expect(await registrations.get(channel)?.(TRUSTED, {})).toBe("ts");
    await stopRustBridge();
    await bridge(async () => {
      throw new RustBridgeUnavailableError("down");
    });
    expect(await registrations.get(channel)?.(TRUSTED, {})).toBe("ts");
  });

  it("passes other Rust errors to the caller", async () => {
    await bridge(async () => {
      throw new RustBridgeRpcError(-32000, "boom");
    });
    register({
      [name]: payloadHandler(
        (value) => value,
        () => "ts",
      ),
    });
    await expect(registrations.get(channel)?.(TRUSTED, {})).rejects.toThrow("boom");
  });
});

describe("rustClaudeQuery", () => {
  afterEach(async () => {
    await stopRustBridge();
  });

  it("is off by default and returns one shared factory when the flag is on", async () => {
    const { rustClaudeQuery } = await import("./index");
    expect(rustClaudeQuery({})).toBeUndefined();
    expect(rustClaudeQuery({ CODEBOT_RUST_CLAUDE: "0" })).toBeUndefined();
    const on = { CODEBOT_RUST_CLAUDE: "1", CODEBOT_CLAUDE_HOST_BIN: "/nonexistent/claude-host" };
    const first = rustClaudeQuery(on);
    expect(typeof first).toBe("function");
    expect(rustClaudeQuery(on)).toBe(first);
  });
});

describe("rustRuntimeForApp", () => {
  afterEach(async () => {
    await stopRustBridge();
  });

  it("is null without the flag and starts nothing", async () => {
    const { rustRuntimeForApp } = await import("./index");
    const createClient = vi.fn();
    expect(await rustRuntimeForApp({ env: { CODEBOT_RUST_CORE: "1" }, createClient })).toBeNull();
    expect(createClient).not.toHaveBeenCalled();
  });

  it("is null when the sidecar does not start, so the TypeScript classes run", async () => {
    const { rustRuntimeForApp } = await import("./index");
    expect(await rustRuntimeForApp({ env: { CODEBOT_RUST_RUNTIME: "1" } })).toBeNull();
  });

  it("starts the sidecar and sends runtime calls to it when both flags are on", async () => {
    const { rustRuntimeForApp } = await import("./index");
    const request = vi.fn(async () => null);
    const client = { status: "ready", start: async () => {}, stop: async () => {}, request };
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: A fake client with the three members the bridge uses.
    const fake = client as unknown as RustBridgeClient;
    const env = { CODEBOT_RUST_CORE: "1", CODEBOT_RUST_RUNTIME: "1", CODEBOT_RUST_CORE_BIN: "/x" };
    const runtime = await rustRuntimeForApp({ env, createClient: () => fake });
    expect(runtime).not.toBeNull();
    await runtime?.plan.init(5);
    expect(request).toHaveBeenCalledWith("runtime:planContinuation.init", { limit: 5 });
    // One decision per session.
    expect(await rustRuntimeForApp({ env, createClient: () => fake })).toBe(runtime);
  });
});

describe("stopRustBridge", () => {
  it("is safe when nothing was started, and twice", async () => {
    await stopRustBridge();
    await stopRustBridge();
  });

  it("stops the sidecar and does not wait long for a helper that hangs", async () => {
    const { stopWithin } = await import("./index");
    const started = Date.now();
    await stopWithin(() => new Promise(() => {}), 50);
    expect(Date.now() - started).toBeLessThan(1000);
    await stopWithin(() => Promise.reject(new Error("boom")), 50);
    await stopWithin(() => undefined, 50);
  });

  it("stops a started sidecar", async () => {
    const stop = vi.fn(async () => {});
    const client = { status: "ready", start: async () => {}, stop, request: async () => null };
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: test double for the client
    const fake = client as unknown as RustBridgeClient;
    await startRustBridge({ env: { CODEBOT_RUST_CORE: "1", CODEBOT_RUST_CORE_BIN: "/x" }, createClient: () => fake });
    await stopRustBridge();
    expect(stop).toHaveBeenCalledOnce();
  });
});
