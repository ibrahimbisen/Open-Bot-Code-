// biome-ignore-all lint: generator script, run by hand with bun.
// Generates src/data/net-text.json: the English source texts (with their {placeholders}) that the network tools of
// src/tools/net use. The texts come from the real message catalog, so they are byte-identical; Rust fills the
// placeholders the way `interpolate` of packages/i18n/src/message.ts does.
// Run from the repo root: bun crates/runtime/tools/gen-net-text.ts
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { source } from "../../../packages/i18n/src/messages/en/source";

const KEYS = [
  "error.advanced.featureOff",
  "error.agent.toolRequestInvalid",
  // web_search (AgentService.#searchWeb)
  "error.agent.gone",
  "error.backend.shuttingDown",
  "error.agent.webSearchBusy",
  "error.agent.webSearchSignIn",
  "error.provider.noModel",
  "error.provider.usageLimitReached",
  "error.agent.webSearchFailed",
  // MCP server tools, the user MCP tool call
  "status.agent.mcpToolCall",
  "error.agent.mcpToolDeclined",
  "error.backend.mcpServerStoppedDuringCall",
  "error.backend.mcpSignInAppNeeded",
  "error.agent.mcpServerHeadersNeedHttp",
  "error.agent.mcpServerHeadersNeedPerson",
  "error.agent.mcpServerKeysMove",
  "status.agent.mcpServerChange",
  "status.agent.mcpServerAdd",
  "status.agent.mcpServerHeaders",
  "error.agent.mcpServerDeclined",
  "error.agent.mcpServerNotSaved",
  "status.agent.mcpServerEnable",
  "status.agent.mcpServerDisable",
  "status.agent.mcpServerRemove",
  "error.agent.mcpServerBuiltIn",
  "error.agent.mcpServerUnknown",
  "status.agent.mcpSignInRequested",
  // feedback
  "status.agent.feedbackRecentErrors",
  "status.agent.feedbackSameAs",
  "status.agent.sendIdea",
  "status.agent.reportPhoneProblem",
  "status.agent.reportProblem",
  "status.agent.feedbackSent",
  "status.agent.feedbackWithdrawCommand",
  "status.agent.feedbackWithdrawReason",
  "status.agent.feedbackWithdrawn",
  // the account service client (AuthApiError)
  "error.auth.serviceError",
  // the browser tools (codebot_browser) and suggest_marketplace_app (RT-NET2)
  "error.advanced.browserOff",
  "error.agent.unknown",
  "status.agent.marketplaceSuggested",
] as const;

const texts: Record<string, string> = {};
for (const key of KEYS) {
  const text = (source as Record<string, unknown>)[key];
  if (typeof text !== "string") throw new Error(`no plain source text for ${key}`);
  texts[key] = text;
}
const out = join(dirname(fileURLToPath(import.meta.url)), "..", "src", "data", "net-text.json");
writeFileSync(out, `${JSON.stringify(texts, null, 2)}\n`);
console.log(`wrote ${Object.keys(texts).length} texts to ${out}`);
