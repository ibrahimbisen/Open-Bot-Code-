// @vitest-environment node

import { describe, expect, it } from "vitest";
import { rustAcpFacadeEnabled } from "./providers";
import { rustRemoteEnabled } from "./remote";
import { rustServicesEnabled } from "./services";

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
});
