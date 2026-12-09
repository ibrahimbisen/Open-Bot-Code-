// biome-ignore-all lint: fixture recorder script, run by hand with bun.
// Writes src/app/source_texts.json from the REAL TypeScript i18n catalogue: the English source texts the WhatsApp
// connector posts (`sourceText(...)`), and every text for which `chatFailureReason(text) !== null` (the loop guard
// reads posts of another CodeBot with them). No network.
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/whatsapp/tools/record-texts.ts
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { AGENT_PROVIDERS, agentProviderName } from "@codebot/contracts/agent-providers";
import { sourceText } from "@codebot/i18n/source";
import { source as en } from "../../../packages/i18n/src/messages/en/source";
import { chatFailureReason } from "../../../src/backend/messaging/messaging-types";

const KEYS = [
  "status.messaging.queued",
  "status.messaging.busy",
  "status.messaging.failed",
  "status.messaging.noAnswer",
  "status.messaging.delegated",
  "status.messaging.whatsappNoAgent",
  "status.messaging.whatsappApprovalMenu",
  "status.messaging.whatsappStopMenu",
  "status.messaging.whatsappPairingCode",
  "status.messaging.whatsappPairingApproved",
  "status.messaging.whatsappOwnChat",
  "status.messaging.whatsappWelcomeOwn",
  "status.messaging.whatsappWelcomeDedicated",
  "status.messaging.whatsappOtherCodeBot",
  "status.messaging.whatsappPaused",
  "status.messaging.whatsappOrchestratorName",
  "status.messaging.whatsappOrchestratorTitle",
  "error.messaging.whatsappNotConnected",
  "error.messaging.whatsappUnsupported",
  "error.messaging.whatsappTooManySenders",
  "error.messaging.whatsappNumberNotFound",
  "error.messaging.whatsappSenderNotFound",
  "error.messaging.whatsappRequestEnded",
] as const;

const texts: Record<string, string> = {};
for (const key of KEYS) texts[key] = (en as Record<string, unknown>)[key] as string;
// The interpolation the Rust side does (`{code}`), checked against the real `sourceText`.
const code = sourceText("status.messaging.whatsappPairingCode", { code: "AB12CD" });
if (code !== texts["status.messaging.whatsappPairingCode"].replace("{code}", "AB12CD")) throw new Error("interpolation");

const candidates = new Set<string>();
for (const value of Object.values(en as Record<string, unknown>)) if (typeof value === "string") candidates.add(value);
for (const provider of AGENT_PROVIDERS)
  candidates.add(sourceText("error.provider.signInExpired", { provider: agentProviderName(provider) }));
const failureTexts = [...candidates].filter((text) => chatFailureReason(text) !== null).sort();
// Spot checks: a text that is not a failure, and one that is.
if (chatFailureReason("hello") !== null) throw new Error("hello is not a failure");
if (chatFailureReason(texts["error.messaging.whatsappNotConnected"]) === null) throw new Error("error text");

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "src", "app", "source_texts.json");
writeFileSync(out, `${JSON.stringify({ texts, failureTexts }, null, 1)}\n`);
console.log(`texts ${Object.keys(texts).length}, failure texts ${failureTexts.length} -> ${out}`);
