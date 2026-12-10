// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test passes a recording function where the client type is expected; the recorded calls are the check.
import { existsSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { RustBridgeBusyError, RustBridgeClient, RustBridgeRpcError, RustBridgeUnavailableError } from "./client";
import { type RustSecretStorage, rustServicesEnabled, secretStoresFor, servicesApi } from "./services";

const target = process.env.CARGO_TARGET_DIR ?? "";
const binary = join(target, "debug", process.platform === "win32" ? "codebot-core.exe" : "codebot-core");
const built = target !== "" && existsSync(binary);

describe("rust services adapter", () => {
  it("is off unless the flag is set", () => {
    expect(rustServicesEnabled({})).toBe(false);
    expect(rustServicesEnabled({ CODEBOT_RUST_SERVICES: "0" })).toBe(false);
    expect(rustServicesEnabled({ CODEBOT_RUST_SERVICES: "1" })).toBe(true);
    expect(rustServicesEnabled({ CODEBOT_RUST_SERVICES: " On " })).toBe(true);
  });

  it("sends services: names through the shared connection", async () => {
    const calls: Array<[string, unknown]> = [];
    const api = servicesApi({
      request: ((method: string, params?: unknown) => {
        calls.push([method, params]);
        return Promise.resolve(["http://gpu-box:9999/v1"]);
      }) as RustBridgeClient["request"],
    });
    expect(await api.hostScanTargets("gpu-box:9999")).toEqual(["http://gpu-box:9999/v1"]);
    await api.agentCommandForm("~/bin/agent", "darwin");
    expect(calls).toEqual([
      ["services:models.hostScan", { input: "gpu-box:9999" }],
      ["services:agents.commandForm", { command: "~/bin/agent", platform: "darwin" }],
    ]);
  });

  it("asks Rust for the cipher key again only after a call that did not reach it", async () => {
    const answers: Array<() => Promise<unknown>> = [
      () => Promise.reject(new RustBridgeUnavailableError("The sidecar is starting again.")),
      () => Promise.reject(new RustBridgeBusyError("Too many requests are open.")),
      () => Promise.resolve({ value: true, reason: null }),
    ];
    const methods: string[] = [];
    const client = {
      request: ((method: string) => {
        methods.push(method);
        return (answers.shift() ?? (() => Promise.resolve({ value: true, reason: null })))();
      }) as RustBridgeClient["request"],
    };
    // Each storage has its own link: Rust is asked once per link.
    const storage = (): RustSecretStorage => ({
      link: {},
      params: () => ({
        platform: "darwin",
        appName: "Test",
        userData: "/tmp/u",
        keyPath: "/tmp/u/secret-storage.key",
        ready: true,
        available: true,
        linuxBackend: null,
        unavailableMessage: "No secure storage.",
      }),
      keyFileMade: () => undefined,
    });
    const cipher = { rust: storage() };
    const source = () => Promise.resolve(client);
    expect(await secretStoresFor(source, cipher)).toBeUndefined();
    expect(await secretStoresFor(source, cipher)).toBeUndefined();
    expect(await secretStoresFor(source, cipher)).toBeDefined();
    expect(await secretStoresFor(source, cipher)).toBeDefined();
    expect(methods).toEqual(Array(3).fill("services:secretStorage.prepare"));
    // A "no" from Rust (no key: a denied Keychain prompt) and an unknown method are kept: Rust is not asked again.
    for (const answer of [
      () => Promise.resolve({ value: false, reason: "no key" }),
      () => Promise.reject(new RustBridgeRpcError(-32601, "Unknown method.")),
    ]) {
      methods.length = 0;
      answers.push(answer);
      const other = { rust: storage() };
      expect(await secretStoresFor(source, other)).toBeUndefined();
      expect(await secretStoresFor(source, other)).toBeUndefined();
      expect(methods).toEqual(["services:secretStorage.prepare"]);
    }
  });

  it.skipIf(!built || process.platform === "win32")("talks to the real codebot-core sidecar", async () => {
    const client = new RustBridgeClient({ command: binary });
    await client.start();
    try {
      const api = servicesApi(client);
      expect(await api.hostScanTargets("gpu-box:9999")).toEqual([
        "http://gpu-box:9999/v1",
        "http://gpu-box:11434/v1",
        "http://gpu-box:1234/v1",
        "http://gpu-box:8000/v1",
      ]);
      expect(await api.bitwardenServerAddress("http://insecure.example")).toBeNull();
      expect(await api.agentCommandForm("~/bin/agent")).toBe("home");
      await expect(client.request("services:nope", {})).rejects.toBeInstanceOf(RustBridgeRpcError);
    } finally {
      await client.stop();
    }
  });
});
