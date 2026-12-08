import { existsSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  servicesApi,
  RustServicesClient,
  RustServicesError,
  resolveServicesProbeBinary,
  rustServicesEnabled,
} from "./services";

describe("rust services adapter", () => {
  it("is off unless the flag is set", () => {
    expect(rustServicesEnabled({})).toBe(false);
    expect(rustServicesEnabled({ CODEBOT_RUST_SERVICES: "0" })).toBe(false);
    expect(rustServicesEnabled({ CODEBOT_RUST_SERVICES: "1" })).toBe(true);
    expect(rustServicesEnabled({ CODEBOT_RUST_SERVICES: " On " })).toBe(true);
  });

  it("uses the override path first", () => {
    expect(resolveServicesProbeBinary({ CODEBOT_SERVICES_PROBE_BIN: "/x/probe" })).toBe("/x/probe");
  });

  const binary = resolveServicesProbeBinary();
  it.skipIf(!existsSync(binary))("talks to the real services-probe", async () => {
    const client = new RustServicesClient(binary);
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
      await expect(client.request("services:nope", {})).rejects.toBeInstanceOf(RustServicesError);
    } finally {
      client.stop();
    }
  });
});
