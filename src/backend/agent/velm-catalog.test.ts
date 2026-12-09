import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it, vi } from "vitest";
import { z } from "zod";

/**
 * The Velm tools in the CodeBot catalog (src/backend/codebot-tools.ts) and in the Rust one
 * (crates/runtime/src/tool_catalog.rs): the Rust catalog is the generated data file with its `velm` entries put back
 * after `velm.after` while CODEBOT_VELM is on. Both must give the same catalog.
 */
const DATA_URL = new URL("../../../crates/runtime/src/data/tool-catalog.json", import.meta.url);
const VELM_RUNS_HERE = process.platform === "darwin" || process.platform === "win32";

const entry = z.object({
  namespace: z.string(),
  tool: z.string(),
  name: z.string(),
  description: z.string(),
  inputSchema: z.record(z.string(), z.unknown()),
});
const data = z.object({
  catalog: z.array(entry),
  velm: z.object({ after: z.string(), catalog: z.array(entry) }),
});

async function catalogWith(env: Record<string, string | undefined>) {
  vi.resetModules();
  for (const [name, value] of Object.entries(env)) vi.stubEnv(name, value);
  const { BUILTIN_TOOL_CATALOG } = await import("./tool-catalog");
  return z.array(entry).parse(JSON.parse(JSON.stringify(BUILTIN_TOOL_CATALOG)));
}

afterEach(() => {
  vi.unstubAllEnvs();
  vi.resetModules();
});

describe("the Velm tools in the CodeBot catalog", () => {
  it("are left out while Velm or the Rust core is off", async () => {
    for (const env of [
      { CODEBOT_VELM: undefined, CODEBOT_RUST_CORE: "1" },
      { CODEBOT_VELM: "0", CODEBOT_RUST_CORE: "1" },
      { CODEBOT_VELM: "1", CODEBOT_RUST_CORE: undefined },
    ]) {
      const catalog = await catalogWith(env);
      expect(catalog.filter((item) => item.tool.startsWith("velm_"))).toEqual([]);
    }
  });

  it.skipIf(!VELM_RUNS_HERE)(
    "are where the Rust catalog puts them, with the same entries, while Velm is on",
    async () => {
      const catalog = await catalogWith({ CODEBOT_VELM: "1", CODEBOT_RUST_CORE: "1" });
      const file = data.parse(JSON.parse(readFileSync(DATA_URL, "utf8")));
      const at = file.catalog.findIndex((item) => item.tool === file.velm.after) + 1;
      expect(at).toBeGreaterThan(0);
      const rust = [...file.catalog.slice(0, at), ...file.velm.catalog, ...file.catalog.slice(at)];
      expect(catalog.map((item) => item.name)).toEqual(rust.map((item) => item.name));
      expect(catalog).toEqual(rust);
    },
  );
});
