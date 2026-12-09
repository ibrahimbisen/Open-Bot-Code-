// biome-ignore-all lint: generator script, run by hand with bun; it reads the real provider table and texts.
// Generates src/data/provider-errors.json: provider ids with display names, the key-only providers and the English
// texts of refusedSessionFailure. Run from the repo root:
//   bun crates/runtime/tools/gen-provider-errors.ts          (write)
//   bun crates/runtime/tools/gen-provider-errors.ts --check  (exit 1 when stale)
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { AGENT_PROVIDERS, agentProviderName, KEY_ONLY_PROVIDERS } from "@codebot/contracts/agent-providers";
import { sourceText } from "@codebot/i18n/source";

export const PROVIDER_ERRORS_PATH = join(dirname(fileURLToPath(import.meta.url)), "..", "src", "data", "provider-errors.json");
const KEYS = [
  "foreignReasoning", "blankHistoryText", "codexHistoryItemMissing", "codexRequestRefused", "codexAudioRefused", "imageTooSmall",
  "imageTooLarge", "imageCountLimit", "imageUnreadable", "requestTooLarge", "opencodeUnreadableContent", "opencodeSessionRejected",
  "opencodeInputRefused", "antigravitySessionRejected", "antigravityHistoryUnreadable", "acpTurnStuck", "opencodeContextTooSmall",
  "opencodeCompactionFailed", "museMcpStartupFault", "claudeSessionMissing", "opencodeSessionMissing", "claudeContextFull",
];

export function buildProviderErrorData() {
  return {
    providers: AGENT_PROVIDERS.map((id) => ({ id, name: agentProviderName(id) })),
    keyOnly: [...KEY_ONLY_PROVIDERS],
    texts: Object.fromEntries(KEYS.map((k) => [`error.provider.${k}`, sourceText(`error.provider.${k}` as never, { provider: "{provider}" } as never)])),
  };
}

if (import.meta.main) {
  const text = `${JSON.stringify(buildProviderErrorData())}\n`;
  if (process.argv.includes("--check")) {
    let current = "";
    try {
      current = readFileSync(PROVIDER_ERRORS_PATH, "utf8");
    } catch {}
    if (current !== text) {
      console.error("src/data/provider-errors.json is stale: run bun crates/runtime/tools/gen-provider-errors.ts");
      process.exit(1);
    }
    console.log("provider-errors.json is current");
  } else {
    writeFileSync(PROVIDER_ERRORS_PATH, text);
    console.log(`wrote ${PROVIDER_ERRORS_PATH}`);
  }
}
