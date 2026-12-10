import type { ExplorerChange } from "@codebot/contracts/ipc";
import { describe, expect, it } from "vitest";
import type { ExplorerService } from "../explorer/explorer-service";
import { rustWorkspaceEnabled, type WorkspaceRpc, withRustExplorer } from "./workspace";

function fakeClient() {
  const calls: Array<{ method: string; params: unknown }> = [];
  const listeners = new Set<(event: string, payload: unknown) => void>();
  const client: WorkspaceRpc = {
    request: ((method: string, params?: unknown) => {
      calls.push({ method, params });
      return Promise.resolve(null);
      // biome-ignore lint/nursery/noUnsafeTypeAssertion: The value comes from an untyped boundary (JSON line, Electron IPC); the shape is checked by the surrounding code.
    }) as WorkspaceRpc["request"],
    onEvent: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
  return {
    client,
    calls,
    // biome-ignore lint/suspicious/useIterableCallbackReturn: The callback only removes a listener; its result is unused.
    emit: (event: string, payload: unknown) => listeners.forEach((l) => l(event, payload)),
    listeners,
  };
}

// biome-ignore lint/nursery/noUnsafeTypeAssertion: The value comes from an untyped boundary (JSON line, Electron IPC); the shape is checked by the surrounding code.
const base = { unwatchAll: () => undefined, unwatch: () => undefined } as unknown as ExplorerService;
const scope = { agentId: "agent-1" };

describe("rustWorkspaceEnabled", () => {
  it("is off by default", () => {
    expect(rustWorkspaceEnabled({})).toBe(false);
    expect(rustWorkspaceEnabled({ CODEBOT_RUST_WORKSPACE: "1" })).toBe(true);
  });
});

describe("withRustExplorer", () => {
  it("sends folders and the git search path with every call", async () => {
    const { client, calls } = fakeClient();
    const explorer = withRustExplorer(base, client, {
      folders: () => ["/work"],
      gitSearchPath: async () => "/usr/bin",
    });
    await explorer.files.list({ scope, path: "/work" });
    await explorer.git.status({ scope, root: "/work", ignored: false });
    expect(calls[0]).toEqual({
      method: "explorer:list",
      params: { serverId: "local", payload: { scope, path: "/work" }, folders: ["/work"] },
    });
    expect(calls[1]?.params).toMatchObject({ searchPath: "/usr/bin", folders: ["/work"] });
    await explorer.files.roots(scope);
    expect(calls[2]?.params).toMatchObject({ payload: scope });
  });

  it("forwards change events for the watched scope and stops after unwatch", async () => {
    const { client, calls, emit, listeners } = fakeClient();
    const explorer = withRustExplorer(base, client, { folders: () => ["/work"] });
    const seen: ExplorerChange[] = [];
    await explorer.watch("1", { scope, expanded: [] }, (change) => seen.push(change));
    const change = {
      serverId: "local",
      scope,
      directories: [],
      files: ["/work/a"],
      roots: false,
      git: false,
      overflow: false,
    };
    // The sidecar names the watching window (`subscriber`, for the Tauri shell); the page never sees it.
    emit("explorer:changed", { ...change, subscriber: "main" });
    emit("explorer:changed", { ...change, scope: { agentId: "other" } });
    emit("other:event", change);
    expect(seen).toEqual([change]);
    expect(Object.keys(seen[0] ?? {})).not.toContain("subscriber");
    explorer.unwatch("1", scope);
    expect(listeners.size).toBe(0);
    expect(calls.map((c) => c.method)).toEqual(["explorer:watch", "explorer:unwatch"]);
  });

  it("runs in the TypeScript service while the client source gives nothing", async () => {
    const listed = { path: "/work", entries: [] };
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: The value comes from an untyped boundary (JSON line, Electron IPC); the shape is checked by the surrounding code.
    const ts = { ...base, files: { list: async () => listed } } as unknown as ExplorerService;
    const explorer = withRustExplorer(ts, () => undefined, { folders: () => ["/work"] });
    await expect(explorer.files.list({ scope, path: "/work" })).resolves.toBe(listed);
  });
});
