// @vitest-environment node

import { describe, expect, it } from "vitest";
import { rustAcpFacadeEnabled, rustProvidersEnabled } from "./providers";
import { rustRemoteEnabled } from "./remote";
import { rustServicesEnabled } from "./services";
import { rustTeamEnabled } from "./team";

const ENVS = [{}, { X: "1" }, { CODEBOT_RUST_REMOTE: "0" }, { CODEBOT_RUST_REMOTE: "" }];

describe("each Rust part has its own flag, off by default", () => {
  it("remote", () => {
    for (const env of ENVS) expect(rustRemoteEnabled(env)).toBe(false);
    expect(rustRemoteEnabled({ CODEBOT_RUST_REMOTE: "1" })).toBe(true);
    expect(rustRemoteEnabled({ CODEBOT_RUST_SERVICES: "1", CODEBOT_RUST_PROVIDERS: "1" })).toBe(false);
  });

  it("services", () => {
    for (const env of ENVS) expect(rustServicesEnabled(env)).toBe(false);
    expect(rustServicesEnabled({ CODEBOT_RUST_SERVICES: "on" })).toBe(true);
    expect(rustServicesEnabled({ CODEBOT_RUST_REMOTE: "1" })).toBe(false);
  });

  it("ACP facade needs both flags", () => {
    expect(rustAcpFacadeEnabled({})).toBe(false);
    expect(rustAcpFacadeEnabled({ CODEBOT_RUST_ACP_FACADE: "1" })).toBe(false);
    expect(rustAcpFacadeEnabled({ CODEBOT_RUST_PROVIDERS: "1" })).toBe(false);
    expect(rustAcpFacadeEnabled({ CODEBOT_RUST_PROVIDERS: "1", CODEBOT_RUST_ACP_FACADE: "1" })).toBe(true);
  });

  // Decision (user, 2026-12-08): custom ACP agents use the facade when providers AND facade are on; providers on and
  // facade off use the older direct pipe connection; providers off use TypeScript. provider-drivers.ts `acpClient()`
  // asks the facade first (only for provider "acp"), then the pipe, then the TS client, exactly in that order.
  it("ACP routing: facade, then pipe, then TypeScript", () => {
    const route = (env: NodeJS.ProcessEnv) =>
      rustAcpFacadeEnabled(env) ? "facade" : rustProvidersEnabled(env) ? "pipe" : "ts";
    expect(route({ CODEBOT_RUST_PROVIDERS: "1", CODEBOT_RUST_ACP_FACADE: "1" })).toBe("facade");
    expect(route({ CODEBOT_RUST_PROVIDERS: "1" })).toBe("pipe");
    expect(route({ CODEBOT_RUST_PROVIDERS: "1", CODEBOT_RUST_ACP_FACADE: "0" })).toBe("pipe");
    expect(route({})).toBe("ts");
    expect(route({ CODEBOT_RUST_ACP_FACADE: "1" })).toBe("ts");
  });

  it("remote stays off by default (decision: do not switch it on)", () => {
    expect(rustRemoteEnabled({ CODEBOT_RUST_PROVIDERS: "1", CODEBOT_RUST_ACP_FACADE: "1" })).toBe(false);
  });

  it("team has its own flag, off by default", () => {
    for (const env of ENVS) expect(rustTeamEnabled(env)).toBe(false);
    expect(rustTeamEnabled({ CODEBOT_RUST_TEAM: "1" })).toBe(true);
  });
});
