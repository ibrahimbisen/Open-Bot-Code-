import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { buildProviderErrorData, PROVIDER_ERRORS_PATH } from "../../../crates/runtime/tools/gen-provider-errors";
import { buildToolCatalogData, DATA_PATH } from "../../../crates/runtime/tools/gen-tool-catalog";

describe("Rust runtime tool catalog data", () => {
  it("is current: crates/runtime/src/data/tool-catalog.json equals what the real catalog gives", () => {
    const text = `${JSON.stringify(buildToolCatalogData())}\n`;
    // On a mismatch, run: bun crates/runtime/tools/gen-tool-catalog.ts
    expect(readFileSync(DATA_PATH, "utf8") === text).toBe(true);
  });

  it("provider error data is current: crates/runtime/src/data/provider-errors.json", () => {
    const text = `${JSON.stringify(buildProviderErrorData())}\n`;
    // On a mismatch, run: bun crates/runtime/tools/gen-provider-errors.ts
    expect(readFileSync(PROVIDER_ERRORS_PATH, "utf8") === text).toBe(true);
  });
});
