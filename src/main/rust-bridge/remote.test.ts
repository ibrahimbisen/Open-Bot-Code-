import { existsSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { RustRemoteHost, resolveRemoteHostBinary, rustRemoteEnabled, rustShortPath } from "./remote";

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

describe("rust remote host driver supervision", () => {
  it.skipIf(!built || process.platform === "win32")(
    "supervises a missing driver without starting anything",
    async () => {
      const host = new RustRemoteHost(binary);
      try {
        await expect(host.cuaState()).rejects.toMatchObject({ code: "NOT_SUPERVISING" });
        const snapshot = await host.supervise({
          executable: null,
          endpoint: { kind: "unix-socket", directory: "/tmp/codebot-cua-test-never-created" },
          supported: true,
          hostBundleId: "com.example.host",
          platform: "darwin",
        });
        expect(snapshot.state.status).toBe("driver-missing");
        expect(snapshot.running).toBe(false);
        const { state } = await host.cuaState();
        expect(state.status).toBe("driver-missing");
        await expect(host.setup()).rejects.toMatchObject({ code: "NOT_RUNNING" });
        await expect(host.bootstrap()).rejects.toMatchObject({ code: "NOT_RUNNING" });
      } finally {
        host.close();
      }
    },
  );
});

describe("rust short path", () => {
  it.skipIf(!built || process.platform === "win32")("prints the path unchanged off Windows", () => {
    expect(rustShortPath("/tmp/ünicode dir", binary)).toBe("/tmp/ünicode dir");
    expect(rustShortPath("/tmp/ascii", binary)).toBe("/tmp/ascii");
  });
});
