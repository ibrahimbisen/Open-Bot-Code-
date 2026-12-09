// biome-ignore-all lint: generator script, run by hand with bun; it reads the real texts and limits.
// Generates src/data/attention.json: the English texts and limits that the attention registry, its prompt helpers
// (prompts.ts) and plan-approval.ts use. Parameters stay as {name} placeholders. Run from the repo root:
//   bun crates/runtime/tools/gen-attention-data.ts          (write)
//   bun crates/runtime/tools/gen-attention-data.ts --check  (exit 1 when stale)
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { AGENT_RUNTIME_ATTENTION_LIMIT, AGENT_RUNTIME_PERMISSION_PATHS_LIMIT, AGENT_RUNTIME_QUESTION_DESCRIPTION_LIMIT, AGENT_RUNTIME_QUESTION_HEADER_LIMIT, AGENT_RUNTIME_TEXT_LIMIT } from "@codebot/contracts/ipc";
import { INPUT_LIMITS } from "@codebot/contracts/input-limits";
import { sourceText } from "@codebot/i18n/source";

export const ATTENTION_DATA_PATH = join(dirname(fileURLToPath(import.meta.url)), "..", "src", "data", "attention.json");

const PLAIN = [
  // RT-A2: QueueControls.steer.
  "error.agent.endpointRemoved",
  "error.backend.steerTurnChanged",
  "error.backend.steerQueuedOnly",
  "error.backend.steerRoutineRun",
  "error.backend.steerUnsupported",
  "status.messaging.approve", "status.agent.planStop", "status.agent.planApprovalHeader", "status.agent.planApprovalEmpty", "status.agent.planApprovalDetail",
  "status.agent.planApproveDetail", "status.agent.planStopDetail", "status.provider.confirmContinue", "status.agent.mcpSignInPageDecline", "status.agent.mcpSignInPageDoneDetail",
  "status.agent.mcpSignInPageDeclineDetail", "error.backend.mcpRequestDeclined", "status.agent.apiKeyScope.agent", "status.agent.uiBlockClosedByMessage",
  "error.backend.approvalInactive", "error.backend.promptInactive", "error.backend.takeoverInactive", "error.backend.authSubmitting", "error.backend.authRequestInactive",
  "error.backend.uiBlockAnswerInvalid", "error.backend.promptAnswerMismatch", "error.backend.uiBlockActionNotAllowed", "error.backend.approvalOwnerOnly",
  "error.backend.feedbackNeedsPhone", "error.backend.browserTabNotFound", "error.backend.secureAuthUnavailable", "error.backend.apiKeySaving", "error.backend.apiKeyAnswerUnreadable",
  "error.backend.apiKeySaveFailed", "error.backend.vaultItemSaving", "error.vault.unavailable", "status.agent.location.shared",
  // queue-controls.ts
  "error.backend.useChannelTaskControls", "error.backend.useChannelTaskControlsWork", "error.backend.queueOrderStale", "error.backend.editFinished",
  "error.backend.editCancelled", "error.backend.editSaved", "error.backend.editSavedDifferent",
  // the form specs of prompts.ts (API key, location, Vault request)
  "status.agent.apiKeyScope.vault", "status.agent.apiKeyScope.label", "status.agent.location.field", "status.agent.location.placeholder",
  "status.agent.location.submit", "status.agent.vaultExpiryHint", "status.agent.vaultSave",
  ...["website", "username", "password", "label", "nameOnCard", "number", "expiry", "securityCode", "fullName", "address", "address2", "city",
    "region", "postalCode", "country", "phone", "email"].map((field) => `status.agent.vaultField.${field}`),
];
const WITH = {
  "status.agent.elicitationMoreOptions": ["options"], "status.agent.mcpSignInPage": ["name", "address", "url"], "error.backend.mcpAppReconnect": ["name"],
  "error.backend.mcpServerSignInPage": ["name"], "error.backend.mcpServerRequestDeclined": ["name"], "status.agent.vaultAdded": ["name"], "status.agent.vaultUpdated": ["name"],
  "status.agent.vaultDeleted": ["name"], "status.agent.takeoverLateCompleted": ["tabId"], "status.agent.takeoverLateCancelled": ["tabId"],
  "status.agent.vaultCardFill": ["card", "site"], "status.agent.vaultCardFillFrames": ["origins"],
} as Record<string, string[]>;

export function buildAttentionData() {
  const t = sourceText as unknown as (key: string, values?: Record<string, string>) => string;
  const texts: Record<string, string> = {};
  for (const key of PLAIN) texts[key] = t(key);
  for (const [key, names] of Object.entries(WITH)) texts[key] = t(key, Object.fromEntries(names.map((n) => [n, `{${n}}`])));
  return {
    texts,
    limits: {
      promptQuestion: INPUT_LIMITS.promptQuestion, promptQuestions: INPUT_LIMITS.promptQuestions, promptOptions: INPUT_LIMITS.promptOptions, promptHeader: INPUT_LIMITS.promptHeader,
      promptOptionLabel: INPUT_LIMITS.promptOptionLabel, promptOptionDescription: INPUT_LIMITS.promptOptionDescription, identifier: INPUT_LIMITS.identifier,
      runtimeText: AGENT_RUNTIME_TEXT_LIMIT, runtimeQuestionHeader: AGENT_RUNTIME_QUESTION_HEADER_LIMIT, runtimeQuestionDescription: AGENT_RUNTIME_QUESTION_DESCRIPTION_LIMIT,
      runtimeAttention: AGENT_RUNTIME_ATTENTION_LIMIT, runtimePermissionPaths: AGENT_RUNTIME_PERMISSION_PATHS_LIMIT,
    },
  };
}

if (import.meta.main) {
  const text = `${JSON.stringify(buildAttentionData())}\n`;
  if (process.argv.includes("--check")) {
    let current = "";
    try {
      current = readFileSync(ATTENTION_DATA_PATH, "utf8");
    } catch {}
    if (current !== text) {
      console.error("src/data/attention.json is stale: run bun crates/runtime/tools/gen-attention-data.ts");
      process.exit(1);
    }
    console.log("attention.json is current");
  } else {
    writeFileSync(ATTENTION_DATA_PATH, text);
    console.log(`wrote ${ATTENTION_DATA_PATH}`);
  }
}
