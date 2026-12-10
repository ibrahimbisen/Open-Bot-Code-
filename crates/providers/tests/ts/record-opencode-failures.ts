// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records the OpenCode flavor's failure texts (src/backend/acp-flavor-opencode.ts: turnFailure, textToolCallFailure,
// restoreFailure, and the remote server flavor) and the provider-diagnostics predicates they use into
// tests/fixtures/opencode-failures.cases.json for acp_opencode.rs.
// Run: bun crates/providers/tests/ts/record-opencode-failures.ts
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { RequestError } from "@agentclientprotocol/sdk";
import { isFreeOpencodeModel } from "@codebot/contracts/ipc";
import { OPENCODE_ACP_FLAVOR, OPENCODE_REMOTE_ACP_FLAVOR } from "../../../../src/backend/acp-flavor-opencode";
import {
  isContextTooSmallFailure,
  isImageCountDiagnostic,
  isImageTooLargeDiagnostic,
  isImageTooSmallDiagnostic,
  isUnreadableContentDiagnostic,
} from "../../../../src/backend/agent/provider-diagnostics";

type ErrorCase =
  | { kind: "request"; code: number; message: string; data?: unknown }
  | { kind: "refusal" }
  | { kind: "other"; text: string };
type Facts = {
  model: string | null;
  endpoint: { name: string; hasCredentials: boolean } | null;
  savedKey: boolean;
  providersWithKey: string[];
  refusalStatus: number | null;
  savedKeyShadowed: boolean;
};

const none: Facts = {
  model: null,
  endpoint: null,
  savedKey: false,
  providersWithKey: [],
  refusalStatus: null,
  savedKeyShadowed: false,
};
const req = (code: number, message: string, data?: unknown): ErrorCase => ({
  kind: "request",
  code,
  message,
  ...(data === undefined ? {} : { data }),
});
const internal = (message: string, data?: unknown) => req(-32603, `Internal error: ${message}`, data);
const toError = (e: ErrorCase): unknown =>
  e.kind === "request"
    ? new RequestError(e.code, e.message, e.data as never)
    : e.kind === "refusal"
      ? "refusal"
      : new Error(e.text);
const detailOf = (e: ErrorCase) =>
  e.kind === "request" ? `RequestError: ${e.message}` : e.kind === "refusal" ? "refusal" : e.text;

const auth = req(-32000, "Authentication required");
const cases: Array<{ name: string; error: ErrorCase; detail?: string; facts?: Partial<Facts> }> = [
  { name: "auth-endpoint-key", error: auth, facts: { endpoint: { name: "My server", hasCredentials: true } } },
  { name: "auth-endpoint-no-key", error: auth, facts: { endpoint: { name: "My server", hasCredentials: false } } },
  { name: "auth-free-model", error: auth, facts: { model: "opencode/beam-free" } },
  { name: "auth-free-pickle", error: auth, facts: { model: "OpenCode/Big-Pickle" } },
  { name: "auth-carefree", error: auth, facts: { model: "opencode/carefree" } },
  { name: "auth-saved-403", error: auth, facts: { model: "opencode-go/kimi", savedKey: true, refusalStatus: 403 } },
  { name: "auth-saved", error: auth, facts: { model: "opencode-go/kimi", savedKey: true, refusalStatus: 401 } },
  {
    name: "auth-saved-shadowed",
    error: auth,
    facts: { model: "opencode-go/kimi", savedKey: true, savedKeyShadowed: true },
  },
  { name: "auth-no-model", error: auth },
  { name: "auth-model-no-provider", error: auth, facts: { model: "gpt" } },
  { name: "auth-provider-stored", error: auth, facts: { model: "anthropic/claude", providersWithKey: ["anthropic"] } },
  { name: "auth-provider-not-stored", error: auth, facts: { model: "anthropic/claude", providersWithKey: ["openai"] } },
  { name: "auth-go-stored", error: auth, facts: { model: "OpenCode-Go/x", providersWithKey: ["OpenCode-Go"] } },
  {
    name: "credentials",
    error: internal("401 Unauthorized"),
    detail: "RequestError: Internal error: 401 Unauthorized: invalid api key",
  },
  { name: "credentials-long", error: { kind: "other", text: "x" }, detail: `Token refresh failed ${"y".repeat(300)}` },
  { name: "service-failure", error: req(-32603, "OpenCode service failure: boom") },
  { name: "internal-failure", error: req(-32603, "Internal error: Internal service failure") },
  { name: "server-lost", error: req(-32603, "x", { errorName: "ServerUnavailable" }) },
  {
    name: "effort-endpoint",
    error: internal("reasoning_effort is not supported by this model"),
    facts: { endpoint: { name: "E", hasCredentials: true } },
  },
  { name: "effort-no-endpoint", error: internal("reasoning_effort is not supported by this model") },
  { name: "refusal", error: { kind: "refusal" } },
  { name: "nvidia-safety", error: internal("input rejected by content safety screening") },
  { name: "other-error", error: { kind: "other", text: "plain failure" } },
  { name: "not-internal-code", error: req(-32602, "rate limit") },
  { name: "free-limit", error: internal("free", { errorName: "provider.free-limit" }) },
  { name: "key-expired", error: internal("x"), detail: "Your API key has expired. Visit the OpenCode Console." },
  { name: "usage-limit", error: internal("You exceeded your current quota, please check your plan") },
  { name: "image-small", error: internal("The image is too small for this model") },
  { name: "image-small-b", error: internal("Image height must be at least 28 pixels") },
  { name: "image-large", error: internal("image exceeds max allowed size") },
  { name: "image-count", error: internal("At most 5 images may be provided in one request") },
  { name: "image-count-bytes", error: internal("20 images exceed the maximum of 10 MB") },
  { name: "image-count-clause", error: internal("no more than 4 images. Try again") },
  { name: "image-count-quota", error: internal("no more than 4 images per minute") },
  { name: "unreadable", error: internal("model is not a multimodal model") },
  { name: "invalid-output", error: internal("bad json", { errorName: "provider.invalid-output" }) },
  { name: "output-limit", error: internal("too long", { errorName: "output-limit" }) },
  {
    name: "output-limit-endpoint",
    error: internal("too long", { errorName: "output-limit" }),
    facts: { endpoint: { name: "E", hasCredentials: false } },
  },
  { name: "reasoning-overlap", error: internal("reasoning start before end") },
  { name: "oom", error: internal("CUDA out of memory") },
  { name: "context", error: internal("prompt is longer than the context length") },
  { name: "nvidia-not-served", error: internal("Function 'abc': Not found for account 'x'") },
  { name: "nvidia-degraded", error: internal("DEGRADED function cannot be invoked") },
  { name: "billing", error: internal("Payment required") },
  { name: "rate", error: internal("Rate_limit exceeded") },
  { name: "upload", error: internal("Invalid upload request") },
  { name: "model-not-found", error: internal("model_not_found") },
  { name: "chinese", error: internal("不支持模型 x") },
  { name: "provider-failed", error: internal("502 Bad Gateway") },
  { name: "network", error: internal("fetch failed: ECONNREFUSED") },
  { name: "table-order", error: internal("rate limit: internal server error") },
  { name: "name-internal", error: internal("weird", { errorName: "provider.internal" }) },
  { name: "name-unknown", error: internal("weird", { errorName: "provider.unknown" }) },
  { name: "name-no-route", error: internal("weird", { errorName: "provider.no-route" }) },
  { name: "unmatched", error: internal("something else happened") },
  { name: "long-detail", error: internal(`rate limit ${"z".repeat(400)}`) },
  { name: "secret", error: internal("rate limit for key sk-SECRET") },
  {
    name: "remote-lost",
    error: req(-32603, "x", { errorName: "RemoteServerLost", message: "socket closed sk-SECRET" }),
  },
  { name: "remote-lost-no-message", error: req(-32603, "x", { errorName: "RemoteServerLost" }) },
  { name: "remote-unauthorized", error: req(-32603, "x", { errorName: "RemoteUnauthorized" }) },
];

const redact = (text: string) => text.replaceAll("sk-SECRET", "[redacted]");
const run = (flavor: typeof OPENCODE_ACP_FLAVOR, c: (typeof cases)[number]) => {
  const facts = { ...none, ...c.facts };
  const logs: string[] = [];
  const detail = c.detail ?? detailOf(c.error);
  const shown = flavor.turnFailure!(
    toError(c.error),
    detail,
    redact,
    (text) => logs.push(text),
    facts.model,
    facts.endpoint,
    facts.savedKey,
    (provider) => facts.providersWithKey.includes(provider),
    "OpenCode",
    () => facts.refusalStatus,
    () => facts.savedKeyShadowed,
  );
  return { shown, logs };
};

const turnFailure = cases.map((c) => ({
  name: c.name,
  error: c.error,
  detail: c.detail ?? detailOf(c.error),
  facts: { ...none, ...c.facts },
  local: run(OPENCODE_ACP_FLAVOR, c),
  remote: run(OPENCODE_REMOTE_ACP_FLAVOR, c),
}));

const answers = [
  "plain answer",
  'Done.\n<function_calls><invoke name="x">{}</invoke></function_calls>',
  "Done.\n  <tool_call>{}</tool_call>\n",
  "<ns.x:tool_calls a=1>…</ns.x:tool_calls>",
  "text <function_calls>x</function_calls>",
  "x\n|DSML|function_calls>y</|DSML|function_calls>",
  "x\n<｜DSML｜invoke>y</｜DSML｜invoke>",
  "x\n<｜tool▁calls▁begin｜>stuff<｜tool▁calls▁end｜>",
  'x\n[Assistant tool call]: read_file({"path": 1})',
  'x\n[Assistant tool call]: read_file({"path": 1}) more',
  "<execute>\nrun\n</execute>   ",
  "<executes>x</executes>",
];
const textToolCall = answers.map((answer) => ({ answer, out: OPENCODE_ACP_FLAVOR.textToolCallFailure!(answer) }));

const restoreErrors: ErrorCase[] = [
  req(-32603, "x", { errorName: "ServiceUnavailableError" }),
  req(-32603, "OpenCode service failure"),
  req(-32602, "OpenCode service failure"),
  req(-32603, "other"),
  { kind: "other", text: "OpenCode service failure" },
];
const restore = restoreErrors.flatMap((error) =>
  ["resume", "load"].map((method) => ({
    error,
    method,
    local: OPENCODE_ACP_FLAVOR.restoreFailure!(toError(error), method as "resume" | "load"),
    remote: OPENCODE_REMOTE_ACP_FLAVOR.restoreFailure!(toError(error), method as "resume" | "load"),
  })),
);

const diagnosticTexts = [
  "Image too small",
  "image width must be at least 10 px",
  "width must be at least 10 px",
  "must be larger than factor 28",
  "image length and width do not meet the model restrictions",
  "Image exceeds the maximum dimensions",
  "image exceed max allowed size",
  "a maximum of 3 images may be provided",
  "too many images in this request",
  "12 images exceeds the maximum of 10",
  "12 images exceed the maximum of 10MB",
  "12 images exceeded maximum of 10 images",
  "message contains more images than the limit of 8",
  "maximum number of images",
  "at most 2 image-x",
  "at most 2 images",
  "at most 2 images per day",
  "quota: at most 2 images",
  "[unsupported_content_type]",
  "does not support media type image/png",
  "doesn’t support image input",
  "model accepts text-only",
  "content.type is invalid, allowed values: ['text']",
  "content.type is invalid, allowed values: [\\'text\\']",
  "nothing to compact (session too small)",
  "context_length_exceeded",
  "leaves no room for generation",
  "fine",
];
const diagnostics = diagnosticTexts.map((text) => ({
  text,
  small: isImageTooSmallDiagnostic(text),
  large: isImageTooLargeDiagnostic(text),
  count: isImageCountDiagnostic(text),
  unreadable: isUnreadableContentDiagnostic(text),
  context: isContextTooSmallFailure(text),
}));

const freeModels = [
  ["opencode/big-pickle", "x"],
  [" OpenCode/Big-Pickle ", ""],
  ["a", "Beam Free"],
  ["a", "beam-free "],
  ["a", "carefree"],
  ["a", "FREE"],
  ["a", "free model"],
  ["a", "x_free"],
].map(([id, name]) => ({ id, name, free: isFreeOpencodeModel(id!, name!) }));

const out = { turnFailure, textToolCall, restore, diagnostics, freeModels };
writeFileSync(
  resolve(import.meta.dir, "../fixtures/opencode-failures.cases.json"),
  `${JSON.stringify(out, null, 1)}\n`,
);
console.log(
  "wrote",
  turnFailure.length,
  "turn failures,",
  textToolCall.length,
  "answers,",
  diagnostics.length,
  "diagnostics",
);
