// biome-ignore-all lint: generator script, run by hand with bun; it reads the real constants.
// Generates src/data/routine-tools.json: the limits, lists and texts that the routine tools (list_routines, create_routine,
// update_routine, delete_routine, test_routine and the webhook routine tools) use. Run from the repo root:
//   bun crates/runtime/tools/gen-routine-tools-data.ts          (write)
//   bun crates/runtime/tools/gen-routine-tools-data.ts --check  (exit 1 when stale)
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { INPUT_LIMITS } from "@codebot/contracts/input-limits";
import { ROUTINE_LIMIT_POLICIES, ROUTINE_MISSED_POLICIES, ROUTINE_RUN_PLACES } from "@codebot/contracts/ipc";
import { ROUTINE_LIST_TRUNCATION_NOTE } from "../../../src/backend/agent/routine-tools";
import { webhookRoutineToolResult } from "../../../src/backend/agent/webhook-routine-tool";

export const ROUTINE_TOOLS_DATA_PATH = join(dirname(fileURLToPath(import.meta.url)), "..", "src", "data", "routine-tools.json");

export function buildRoutineToolsData() {
  const routine: any = { id: "ID", name: "N", active: true, trigger: { kind: "webhook", eventType: null, filters: [], url: null } };
  const plain: any = webhookRoutineToolResult(routine, false);
  return {
    limits: { identifier: INPUT_LIMITS.identifier, routineName: INPUT_LIMITS.routineName, routineInstruction: INPUT_LIMITS.routineInstruction },
    limitPolicies: [...ROUTINE_LIMIT_POLICIES],
    missedPolicies: [...ROUTINE_MISSED_POLICIES],
    runPlaces: [...ROUTINE_RUN_PLACES],
    truncationNote: ROUTINE_LIST_TRUNCATION_NOTE,
    webhook: {
      request: plain.request,
      urlPending: plain.urlPending,
      secretUpdated: (webhookRoutineToolResult(routine, false, true) as any).secret,
      secretCard: (webhookRoutineToolResult(routine, true) as any).secret,
      secretPlain: plain.secret,
      secretKeyTemplate: plain.secretKey.replace("WEBHOOK_SECRET_ID", "{key}"),
    },
  };
}

if (import.meta.main) {
  const text = `${JSON.stringify(buildRoutineToolsData())}\n`;
  if (process.argv.includes("--check")) {
    let current = "";
    try {
      current = readFileSync(ROUTINE_TOOLS_DATA_PATH, "utf8");
    } catch {}
    if (current !== text) {
      console.error("src/data/routine-tools.json is stale: run bun crates/runtime/tools/gen-routine-tools-data.ts");
      process.exit(1);
    }
    console.log("routine-tools.json is current");
  } else {
    writeFileSync(ROUTINE_TOOLS_DATA_PATH, text);
    console.log(`wrote ${ROUTINE_TOOLS_DATA_PATH}`);
  }
}
