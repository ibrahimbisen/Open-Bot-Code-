// biome-ignore-all lint: generator script, run by hand with bun; it reads the real texts.
// Generates src/data/scheduler.json: the English texts the routine scheduler uses. Run from the repo root:
//   bun crates/runtime/tools/gen-scheduler-data.ts          (write)
//   bun crates/runtime/tools/gen-scheduler-data.ts --check  (exit 1 when stale)
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { sourceText } from "@codebot/i18n/source";

export const SCHEDULER_DATA_PATH = join(dirname(fileURLToPath(import.meta.url)), "..", "src", "data", "scheduler.json");
const KEYS = ["error.backend.routineRunStarting", "error.backend.routineRunNoSession", "error.backend.routineRunFailedNoReason", "error.backend.routineGone", "error.backend.routineWaitForAgent", "error.backend.routineDeletionBusy"];

export function buildSchedulerData() {
  return {
    texts: {
      ...Object.fromEntries(KEYS.map((k) => [k, (sourceText as unknown as (key: string) => string)(k)])),
      "error.agent.unknown": sourceText("error.agent.unknown" as never, { id: "{id}" } as never),
    },
  };
}

if (import.meta.main) {
  const text = `${JSON.stringify(buildSchedulerData())}\n`;
  if (process.argv.includes("--check")) {
    let current = "";
    try {
      current = readFileSync(SCHEDULER_DATA_PATH, "utf8");
    } catch {}
    if (current !== text) {
      console.error("src/data/scheduler.json is stale: run bun crates/runtime/tools/gen-scheduler-data.ts");
      process.exit(1);
    }
    console.log("scheduler.json is current");
  } else {
    writeFileSync(SCHEDULER_DATA_PATH, text);
    console.log(`wrote ${SCHEDULER_DATA_PATH}`);
  }
}
