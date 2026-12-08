import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { loadFixtures, ReplayErrorReply, replayFixtures, stubTransport } from "../../../tests/conformance/replay";
import { RustBridgeClient, RustBridgeRpcError } from "./client";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const fixtureDir = join(root, "tests", "conformance", "fixtures");
const fixtures = loadFixtures(fixtureDir);
const binary =
  process.env.CODEBOT_RUST_CORE_BIN ??
  join(process.env.CARGO_TARGET_DIR ?? join(root, "target"), "debug", "codebot-core");

describe("conformance fixtures", () => {
  it("has at least 20 fixtures", () => {
    expect(fixtures.length).toBeGreaterThanOrEqual(20);
  });

  it("replays against the TypeScript stub", async () => {
    expect(await replayFixtures(fixtures, stubTransport(fixtures))).toEqual([]);
  });

  it("detects a mismatch", async () => {
    const wrong = fixtures.map((f) => ({ ...f, outcome: { result: "different" } }));
    expect((await replayFixtures(wrong, stubTransport(fixtures))).length).toBeGreaterThan(0);
  });

  it.skipIf(!existsSync(binary))("replays against the real codebot-core stub", async () => {
    const client = new RustBridgeClient({ command: binary, args: ["--stub-fixtures", fixtureDir] });
    try {
      await client.start();
      const problems = await replayFixtures(fixtures, {
        async call(method, params, onEvent) {
          const off = client.onEvent((event, payload) => onEvent({ event, payload }));
          try {
            return await client.request(method, params);
          } catch (error) {
            if (error instanceof RustBridgeRpcError) throw new ReplayErrorReply(error.code, error.message);
            throw error;
          } finally {
            off();
          }
        },
      });
      expect(problems).toEqual([]);
    } finally {
      await client.stop();
    }
  });
});
