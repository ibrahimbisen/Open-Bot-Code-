import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { ATTENTION_DATA_PATH, buildAttentionData } from "../../../crates/runtime/tools/gen-attention-data";
import { buildProviderErrorData, PROVIDER_ERRORS_PATH } from "../../../crates/runtime/tools/gen-provider-errors";
import { buildRoutineToolsData, ROUTINE_TOOLS_DATA_PATH } from "../../../crates/runtime/tools/gen-routine-tools-data";
import { buildSchedulerData, SCHEDULER_DATA_PATH } from "../../../crates/runtime/tools/gen-scheduler-data";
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

  it("scheduler texts are current: crates/runtime/src/data/scheduler.json", () => {
    const text = `${JSON.stringify(buildSchedulerData())}\n`;
    // On a mismatch, run: bun crates/runtime/tools/gen-scheduler-data.ts
    expect(readFileSync(SCHEDULER_DATA_PATH, "utf8") === text).toBe(true);
  });

  it("routine tool data is current: crates/runtime/src/data/routine-tools.json", () => {
    const text = `${JSON.stringify(buildRoutineToolsData())}\n`;
    // On a mismatch, run: bun crates/runtime/tools/gen-routine-tools-data.ts
    expect(readFileSync(ROUTINE_TOOLS_DATA_PATH, "utf8") === text).toBe(true);
  });

  it("attention texts and limits are current: crates/runtime/src/data/attention.json", () => {
    const text = `${JSON.stringify(buildAttentionData())}\n`;
    // On a mismatch, run: bun crates/runtime/tools/gen-attention-data.ts
    expect(readFileSync(ATTENTION_DATA_PATH, "utf8") === text).toBe(true);
  });
});
