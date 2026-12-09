// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/provider-errors.json from the real refusedSessionFailure, the error predicates of thread-items.ts
// and classifyFailure (string input). Run from the repo root:  bun crates/runtime/tools/record-provider-errors.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { RequestError } from "@agentclientprotocol/sdk";
import { AGENT_PROVIDERS } from "@codebot/contracts/agent-providers";
import { classifyFailure } from "@codebot/telemetry";
import { MissingClaudeSessionError, MissingPiSessionError, RequestTimeoutError } from "../../../src/backend/agent-client";
import { AppServerError } from "../../../src/backend/app-server-client";
import {
  isArchivedThreadError,
  isCodexCompactionRefusal,
  isCodexMissingRollout,
  isCodexRolloutPending,
  isCodexThreadInUse,
  isMissingProviderSessionError,
  isNonActionableCodexWarning,
  isRequestTimeout,
  refusedSessionFailure,
} from "../../../src/backend/agent/thread-items";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });
function rng(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const pick = <T>(r: () => number, l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;

const PHRASES = [
  "encrypted_content was not issued to this caller", "invalid_encrypted_content", "encrypted content could not be verified", "could not decrypt the provided encrypted_content",
  "text content blocks must contain non-whitespace text", "text content blocks must be non-empty", "Items are not persisted when `store` is set to false", "Items are not persisted when store is set to false",
  '400 Bad Request: {"detail":"Bad Request"}', '{ "detail" : "Bad Request" }, url: https://x', "x 400 Bad Request: {\"detail\":\"Bad Request\"}", "Audio input is not supported", "Audio input is not available",
  "the image is too small", "image height must be at least 10 px", "image width must be at least 1 pixel", "must be larger than factor 28", "Image length and width do not meet the model restrictions",
  "image exceeds the maximum allowed size", "image exceeds max dimensions", "Unable to process input image", "Unable to process input: the file or media data is empty, corrupted, or malformed",
  "at most 5 images may be provided", "too many images in the request", "8 images exceed the maximum of 5", "request has more images than the limit of 3", "at most 20 images per minute", "no more than 10 images; quota per day",
  "request body exceeds 1048576 bytes", "message size exceeds 20 MB limit", "[unsupported_content_type]", "is not a multimodal model", "content part type \"audio\" is not supported", "does not support media type",
  "the request contains invalid parameters", "Internal error: Invalid request parameters", "Upstream request failed: [invalid_request] the request is invalid", "Internal error: Invalid input", "Internal error: Invalid input  ",
  "Request contains an invalid argument", "no renderable messages", "all steps in trajectory are cleared", "contains invalid UTF-8", "does not match to a display_name",
  "messages.3.content.1.thinking.signature: Field required", "messages.0.content.2: Invalid `signature` in `thinking` block", "A turn is already running",
  "Compaction summary did not match the required template", "Compaction produced no summary", "Compaction summary reached the output token limit", "Media strings must be base64", "Local file references must be read with Media.file",
  "MCP startup audit failed", "No conversation found with session ID abc", "Invalid params: session not found: s1", "Prompt is too long: 250000 tokens", "context length exceeded", "maximum context length is 8192", "too many tokens",
  "too many input tokens per minute, wait", "input token count 5000 exceeds the limit", "Skill descriptions were shortened to fit", "Exceeded skills context budget", "Combined user instructions use 5 KB", "Falling back from WebSockets to HTTPS transport.",
  "Under-development features enabled: x", "Configured service tier fast", "Codex could not update marketplace x", "This session was recorded with model gpt", "`[features].multi_agent` is deprecated.",
  "401 unauthorized", "invalid api key", "rate limit exceeded", "too many requests", "insufficient funds", "payment required", "usage limit reached", "you hit your weekly limit", "quota exceeded", "request timed out", "ETIMEDOUT",
  "fetch failed", "socket hang up", "could not connect to server", "cannot connect to the MCP server", "ENOSPC", "permission denied", "service unavailable", "UNAVAILABLE", "HTTP/1.1 503", "API Error: 500", "status code 404", "HTTP 429",
  "content filtered", "model not found", "unknown model gpt-9", "model xyz does not exist", "models/x is not found", "model foo was retired", "empty response", "turn was cancelled", "operation canceled", "bad request", "INVALID_ARGUMENT", "invalid upload request",
  "thread not found: t1", "no rollout found for x", "This chat uses model provider foo, which is no longer configured.", "t is archived", "session unknown", "unknown grok session", "session x not found", "not found: session",
  "failed to submit turn input: ActiveTurnNotSteerable { turn_kind: Compact", "already has an active writer", "is not materialized yet", "list_turns is not supported yet", "paginated_threads is not supported yet", "thread not loaded: t1",
  "invalid paginated history lineage for abc: missing source rollout", "random unrelated text", "", "  ",
];
const PROVIDERS = ["codex", "claude", "opencode", "antigravity", "mistral", "acp", "muse", "pi", "inception", "deepseek", "openrouter", "grok", "cursor", "gemini", "copilot", "hermes", "kimi", "cline", "devin"];
const mutate = (r: () => number, s: string) => {
  const k = r();
  if (k < 0.15) return s.toUpperCase();
  if (k < 0.3) return s.toLowerCase();
  if (k < 0.45) return `error: ${s}.`;
  if (k < 0.55) return `${s} and more\n${pick(r, PHRASES)}`;
  if (k < 0.6) return s.replace(/ /g, "  ");
  return s;
};

const messages: any[] = [];
for (let seed = 1; seed <= 900; seed++) {
  const r = rng(seed * 71);
  const message = mutate(r, pick(r, PHRASES)) + (r() < 0.15 ? ` ${mutate(r, pick(r, PHRASES))}` : "");
  const provider = pick(r, PROVIDERS.filter((p) => (AGENT_PROVIDERS as readonly string[]).includes(p)));
  const contextWindow = pick(r, [null, null, 32_000, 64_000, 128_000]);
  let refused: any;
  try {
    refused = refusedSessionFailure(provider as never, message, contextWindow);
  } catch (e) {
    refused = { threw: (e as Error).message };
  }
  messages.push({ message, provider, contextWindow, refused, cause: classifyFailure(message), warning: isNonActionableCodexWarning(message) });
}

const errors: any[] = [];
const make = (kind: string, message: string, code: number, data: unknown, provider: string, method: string) => {
  switch (kind) {
    case "AppServerError": return new AppServerError(message, code, data);
    case "RequestError": return new RequestError(code, message, data as never);
    case "MissingClaudeSessionError": return new MissingClaudeSessionError(message);
    case "MissingPiSessionError": return new MissingPiSessionError();
    case "RequestTimeoutError": return new RequestTimeoutError(provider, method);
    case "Error": return new Error(message);
    case "string": return message;
    default: return null;
  }
};
for (let seed = 1; seed <= 1200; seed++) {
  const r = rng(seed * 73);
  const kind = pick(r, ["AppServerError", "AppServerError", "RequestError", "MissingClaudeSessionError", "MissingPiSessionError", "RequestTimeoutError", "Error", "Error", "string", "null"]);
  const SPECIAL = ["thread t1 is archived", "t is archived x", "is not materialized yet", "x is not materialized yet", "list_turns is not supported yet", "paginated_threads is not supported yet", "thread not loaded: t1", "invalid paginated history lineage for abc: missing source rollout", "failed to submit turn input: ActiveTurnNotSteerable { turn_kind: Compact }", "already has an active writer", "thread not found: t1", "no rollout found"];
  const message = r() < 0.4 ? pick(r, SPECIAL) : r() < 0.55 ? pick(r, PHRASES) : mutate(r, pick(r, PHRASES));
  const natural = /materialized|thread not loaded|active writer/.test(message) ? -32600 : /not supported yet/.test(message) ? -32601 : /ActiveTurnNotSteerable/.test(message) ? -32603 : null;
  const code = natural !== null && r() < 0.75 ? natural : pick(r, [-32600, -32601, -32603, -32000, 0, 5]);
  const data = pick(r, [undefined, { type: "modelProviderNotConfigured" }, { type: "other" }, "str", null, { type: 5 }]);
  const provider = pick(r, PROVIDERS);
  const method = pick(r, ["thread/start", "turn/steer", "x"]);
  const error = make(kind, message, code, data, provider, method);
  const timeoutMethod = pick(r, [method, "other"]);
  errors.push({
    kind, message: error instanceof Error ? error.message : message, code, data: data ?? null, provider, method,
    archived: isArchivedThreadError(error),
    missingRollout: isCodexMissingRollout(error),
    rolloutPending: isCodexRolloutPending(error),
    compactionRefusal: isCodexCompactionRefusal(error),
    threadInUse: isCodexThreadInUse(error),
    missingSession: isMissingProviderSessionError(error, provider as never),
    requestTimeout: isRequestTimeout(error, timeoutMethod),
    requestTimeoutMethod: timeoutMethod,
  });
  const last = errors[errors.length - 1];
  const m = pick(r, [method, "other"]);
  last.requestTimeoutMethod = m;
  last.requestTimeout = isRequestTimeout(error, m);
}
writeFileSync(join(out, "provider-errors.json"), `${JSON.stringify({ messages, errors })}\n`);
const c = (f: (x: any) => any, l: any[]) => l.filter(f).length;
console.log(JSON.stringify({ messages: messages.length, refused: c((m) => typeof m.refused === "string", messages), threw: c((m) => m.refused?.threw, messages), warnings: c((m) => m.warning, messages), causes: [...new Set(messages.map((m) => m.cause))].length, errors: errors.length, archived: c((e) => e.archived, errors), rollout: c((e) => e.missingRollout, errors), pending: c((e) => e.rolloutPending, errors), session: c((e) => e.missingSession, errors), timeout: c((e) => e.requestTimeout, errors) }));
