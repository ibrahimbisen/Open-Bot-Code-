import { existsSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  RustWorkflowsClient,
  RustWorkflowsError,
  resolveWorkflowsProbeBinary,
  rustWorkflowsEnabled,
  sharedWorkflowsRpc,
  useRustWorkflows,
  workflowsApi,
} from "./workflows";

function fakeClient(reply: unknown = null) {
  const calls: Array<{ method: string; params: unknown }> = [];
  return {
    calls,
    client: {
      request: (method: `workflows:${string}`, params: unknown) => {
        calls.push({ method, params });
        return Promise.resolve(reply);
      },
    },
  };
}

describe("rustWorkflowsEnabled", () => {
  it("is off by default and accepts 1, true, on", () => {
    expect(rustWorkflowsEnabled({})).toBe(false);
    expect(rustWorkflowsEnabled({ CODEBOT_RUST_WORKFLOWS: "0" })).toBe(false);
    for (const value of ["1", "true", " ON "])
      expect(rustWorkflowsEnabled({ CODEBOT_RUST_WORKFLOWS: value })).toBe(true);
  });
});

describe("resolveWorkflowsProbeBinary", () => {
  it("prefers the explicit env path", () => {
    expect(resolveWorkflowsProbeBinary({ CODEBOT_WORKFLOWS_PROBE_BIN: "/x/probe" })).toBe("/x/probe");
  });
});

describe("workflowsApi on the shared core connection", () => {
  it("takes the request of the shared core connection (RustBridgeClient.request)", async () => {
    const calls: Array<[string, unknown]> = [];
    // Same shape as `RustBridgeClient.request`: any method name, optional params.
    const bridge = {
      request: (method: string, params?: unknown) => {
        calls.push([method, params]);
        return Promise.resolve(true);
      },
    };
    expect(await workflowsApi(bridge).folderInside("/a", "/a/b")).toBe(true);
    expect(calls).toEqual([["workflows:project.folderInside", { root: "/a", path: "/a/b" }]]);
  });
});

describe("workflowsApi.projectService", () => {
  it("sends the disk folders with every plan request", async () => {
    const { client, calls } = fakeClient({ change: null });
    const disk = { userData: "/data", sharedRoot: "/codebot/shared" };
    await workflowsApi(client).projectService.planArchive(disk, { id: "p1" }, true, "2027-01-01T00:00:00.000Z");
    await workflowsApi(client).projectService.checkFolder(disk, "/work");
    expect(calls).toEqual([
      {
        method: "workflows:projectService.planArchive",
        params: { ...disk, project: { id: "p1" }, archive: true, nowIso: "2027-01-01T00:00:00.000Z" },
      },
      { method: "workflows:projectService.checkFolder", params: { ...disk, path: "/work" } },
    ]);
  });
});

describe("workflowsApi.planRun", () => {
  it("sends the run, its steps and the clock", async () => {
    const { client, calls } = fakeClient({ declined: null });
    await workflowsApi(client).planRun({
      run: { id: "r1" },
      steps: [{ id: "s1" }],
      workflowTitle: "Post",
      timezone: "UTC",
      now: new Date(5),
    });
    expect(calls).toEqual([
      {
        method: "workflows:engine.plan",
        params: { run: { id: "r1" }, steps: [{ id: "s1" }], workflowTitle: "Post", timezone: "UTC", nowMs: 5 },
      },
    ]);
  });
});

describe("workflowsApi", () => {
  it("sends millisecond times and base64 bodies", async () => {
    const { client, calls } = fakeClient();
    const api = workflowsApi(client);
    await api.nextOccurrence({ kind: "daily" }, "UTC", new Date(1000));
    await api.collapseMissed({ kind: "daily" }, "UTC", new Date(1), new Date(2));
    await api.verifyWebhook({
      format: "native",
      secret: "s",
      timestamp: "1",
      deliveryId: "d",
      body: new TextEncoder().encode("hi"),
      nowMs: 5,
      signature: "sig",
    });
    await api.signWebhook("s", "1", "d", new TextEncoder().encode("hi"));
    expect(calls.map((c) => c.method)).toEqual([
      "workflows:schedule.next",
      "workflows:schedule.collapse",
      "workflows:webhook.verify",
      "workflows:webhook.sign",
    ]);
    expect(calls[0]?.params).toEqual({ schedule: { kind: "daily" }, timezone: "UTC", afterMs: 1000 });
    expect(calls[1]?.params).toMatchObject({ fromMs: 1, nowMs: 2 });
    expect(calls[2]?.params).toMatchObject({ bodyBase64: "aGk=", nowMs: 5 });
    expect(calls[3]?.params).toMatchObject({ bodyBase64: "aGk=" });
  });
});

const probe = resolveWorkflowsProbeBinary();
describe.skipIf(!existsSync(probe))("RustWorkflowsClient with the real probe", () => {
  it("signs, verifies and reports errors", async () => {
    const client = new RustWorkflowsClient(probe);
    try {
      const api = workflowsApi(client);
      const body = new TextEncoder().encode('{"a":1}');
      const signature = await api.signWebhook("secret", "1700000000", "delivery-1", body);
      expect(typeof signature).toBe("string");
      const ok = await api.verifyWebhook({
        format: "native",
        secret: "secret",
        timestamp: "1700000000",
        deliveryId: "delivery-1",
        body,
        nowMs: 1_700_000_000_000,
        signature,
      });
      expect(ok).toBe(true);
      await expect(client.request("workflows:nope", {})).rejects.toBeInstanceOf(RustWorkflowsError);
      expect(await api.folderInside("/a", "/a/b")).toBe(true);
    } finally {
      client.stop();
    }
  });
});

describe("useRustWorkflows", () => {
  it("gives the connection only while CODEBOT_RUST_WORKFLOWS is on, and reads a getter each time", () => {
    const client = { request: () => Promise.resolve(null) };
    let current: typeof client | undefined;
    useRustWorkflows(() => current);
    const on = { CODEBOT_RUST_WORKFLOWS: "1" };
    expect(sharedWorkflowsRpc(on)).toBeNull();
    current = client;
    expect(sharedWorkflowsRpc(on)).toBe(client);
    expect(sharedWorkflowsRpc({})).toBeNull();
    useRustWorkflows(client);
    expect(sharedWorkflowsRpc(on)).toBe(client);
    useRustWorkflows(null);
    expect(sharedWorkflowsRpc(on)).toBeNull();
  });
});
