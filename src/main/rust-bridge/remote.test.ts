import { existsSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { RustRemoteHost, resolveRemoteHostBinary, rustRemoteEnabled } from "./remote";

const target = process.env.CARGO_TARGET_DIR ?? "";
const binary = resolveRemoteHostBinary({ CARGO_TARGET_DIR: target });
const built = target !== "" && existsSync(join(target, "debug", "codebot-remote-host"));

describe("rust remote host adapter", () => {
  it("is off unless the flag is set", () => {
    expect(rustRemoteEnabled({})).toBe(false);
    expect(rustRemoteEnabled({ CODEBOT_RUST_REMOTE: "1" })).toBe(true);
  });

  it.skipIf(!built)("answers over line JSON with the same values as the TS code", async () => {
    const host = new RustRemoteHost(binary);
    try {
      const { hash } = await host.passwordHash("pw", "salt");
      expect(hash).toBe("8221C3FE7B47BA66A79022CE4715451B5D0672EC1FC3F782A948BAA1E30250FE");
      const state = await host.permissionState({ platform: "darwin", supported: true, driverFound: false });
      expect(state.state.status).toBe("driver-missing");
      await expect(host.call("nope")).rejects.toMatchObject({ code: "UNKNOWN_METHOD" });
      await expect(host.listWindows()).rejects.toMatchObject({ code: "NOT_RUNNING" });
    } finally {
      host.close();
    }
  });
});
