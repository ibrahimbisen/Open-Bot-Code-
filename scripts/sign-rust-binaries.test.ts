import { describe, expect, it } from "vitest";
import { codesignArgs, hardenedRuntimeEnabled, isAdHoc } from "./sign-rust-binaries";

describe("sign-rust-binaries", () => {
  it("signs with the hardened runtime, a timestamp and the entitlements", () => {
    expect(
      codesignArgs("/b/codebot-core", {
        identity: "Developer ID Application: Example (TEAM)",
        entitlements: "/e.plist",
      }),
    ).toEqual([
      "--force",
      "--options",
      "runtime",
      "--sign",
      "Developer ID Application: Example (TEAM)",
      "--timestamp",
      "--entitlements",
      "/e.plist",
      "/b/codebot-core",
    ]);
  });

  it("does not ask for a timestamp with an ad hoc identity", () => {
    expect(codesignArgs("/b/x", { identity: "-" })).toEqual(["--force", "--options", "runtime", "--sign", "-", "/b/x"]);
  });

  it("reads the hardened runtime flag from codesign output", () => {
    expect(hardenedRuntimeEnabled("CodeDirectory v=20500 size=500 flags=0x10000(runtime) hashes=10")).toBe(true);
    expect(hardenedRuntimeEnabled("CodeDirectory v=20400 size=500 flags=0x20002(adhoc,linker-signed) hashes=10")).toBe(
      false,
    );
    expect(hardenedRuntimeEnabled("flags=0x10002(adhoc,runtime)")).toBe(true);
    expect(isAdHoc("Signature=adhoc")).toBe(true);
    expect(isAdHoc("Authority=Developer ID Application: Example")).toBe(false);
  });
});
