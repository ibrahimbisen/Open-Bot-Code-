import { describe, expect, it } from "vitest";
import { readRustBridgeFlags } from "./flags";

describe("readRustBridgeFlags", () => {
  it("is off by default", () => {
    expect(readRustBridgeFlags({})).toEqual({ enabled: false, groups: [], binaryOverride: undefined });
  });
  it("ignores groups when the core flag is off", () => {
    expect(readRustBridgeFlags({ CODEBOT_RUST_GROUPS: "app" }).groups).toEqual([]);
  });
  it("reads the flag, groups and binary override", () => {
    const flags = readRustBridgeFlags({
      CODEBOT_RUST_CORE: "1",
      CODEBOT_RUST_GROUPS: " app, explorer ,",
      CODEBOT_RUST_CORE_BIN: " /x/core ",
    });
    expect(flags).toEqual({ enabled: true, groups: ["app", "explorer"], binaryOverride: "/x/core" });
  });
});
