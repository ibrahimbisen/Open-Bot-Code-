import { existsSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  resolveWorkflowsProbeBinary,
  RustWorkflowsClient,
  RustWorkflowsError,
  rustWorkflowsEnabled,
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
    for (const value of ["1", "true", " ON "]) expect(rustWorkflowsEnabled({ CODEBOT_RUST_WORKFLOWS: value })).toBe(true);
  });
});

describe("resolveWorkflowsProbeBinary", () => {
  it("prefers the explicit env path", () => {
    expect(resolveWorkflowsProbeBinary({ CODEBOT_WORKFLOWS_PROBE_BIN: "/x/probe" })).toBe("/x/probe");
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
