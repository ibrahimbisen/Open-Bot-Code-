// Records the pure ACP helpers of the TypeScript code (acp-configuration, acp-flavor*,
// slash-command rows, session steering) into tests/fixtures/acp-helpers.cases.json for acp_helpers.rs.
// Run: bun crates/providers/tests/ts/record-acp-helpers.ts
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { RequestError } from "@agentclientprotocol/sdk";
import { AcpConfiguration, currentModelFromSessionSetup, modelsFromSessionSetup } from "../../../../src/backend/acp-configuration";
import {
  CLINE_ACP_FLAVOR,
  COPILOT_ACP_FLAVOR,
  CURSOR_ACP_FLAVOR,
  customAgentFlavor,
  DEFAULT_ACP_FLAVOR,
  DEVIN_ACP_FLAVOR,
  GROK_ACP_FLAVOR,
  HERMES_ACP_FLAVOR,
  KIMI_ACP_FLAVOR,
  MISTRAL_ACP_FLAVOR,
  shownFailureDetail,
  type AcpFlavor,
} from "../../../../src/backend/acp-flavor";
import { OPENCODE_ACP_FLAVOR, isOpenCodeInternalFailure, isOpenCodeStarting } from "../../../../src/backend/acp-flavor-opencode";
import { acpSessionSteers } from "../../../../src/backend/acp-session-steering";
import { decodeAcpAvailableCommands } from "../../../../src/backend/slash-commands/slash-command-rows";

const mapObject = (map: Map<string, string> | undefined | null) => (map ? [...map.entries()] : null);
const model = (m: ReturnType<typeof modelsFromSessionSetup>[number]) => ({
  ...m,
  reasoningEffortWireValues: mapObject(m.reasoningEffortWireValues),
  usesModelReasoningEffort: m.usesModelReasoningEffort,
});

const select = (id: string, category: string | undefined, current: string, values: Array<string | { name: string; options: string[] }>) => ({
  id, name: id.toUpperCase(), type: "select", ...(category ? { category } : {}), currentValue: current,
  options: values.map((v) => typeof v === "string" ? { value: v, name: `Name ${v}`, description: v === "a" ? "first" : null } : { name: v.name, options: v.options.map((value) => ({ value, name: value })) }),
});
const boolOpt = (id: string, name: string, category?: string, description?: string) => ({ id, name, type: "boolean", currentValue: true, ...(category ? { category } : {}), ...(description ? { description } : {}) });

const setups: Array<{ name: string; response: any; effortCategories?: string[] }> = [
  { name: "empty", response: {} },
  { name: "config model only", response: { configOptions: [select("model", "model", "a", ["a", "b"])] } },
  { name: "config model + thought level", response: { configOptions: [select("model", "model", "a", ["a", "b"]), select("effort", "thought_level", "high", ["low", "Medium", "high", "extra-high", "bogus"])] } },
  { name: "thinking on off", response: { configOptions: [select("model", "model", "a", ["a"]), select("t", "thought_level", "on", ["off", "on"])] } },
  { name: "listed models with meta", response: { models: { currentModelId: " m1 ", availableModels: [
    { modelId: "m1", name: " One ", description: " d ", _meta: { reasoningEfforts: [{ value: "low" }, { value: "HIGH" }, { value: "high" }, { value: "x" }], reasoningEffort: "high", supportsReasoningEffort: true } },
    { modelId: "m1", name: "dup" },
    { modelId: "m2", _meta: { supportsReasoningEffort: false } },
    { modelId: "  " }, { name: "no id" }, "junk", { modelId: "m3", name: "", description: "" },
  ] } } },
  { name: "listed models with config effort", response: { models: { availableModels: [{ modelId: "m1", name: "One" }, { modelId: "m2" }] }, configOptions: [select("e", "thought_level", "medium", ["low", "medium", "very_high"])] } },
  { name: "listed matches config model (not grouped)", response: { models: { currentModelId: "a", availableModels: [{ modelId: "a" }, { modelId: "b" }] }, configOptions: [select("model", "model", "b", ["a", "b"])] } },
  { name: "grouped model config differs from list", response: { models: { currentModelId: "a", availableModels: [{ modelId: "a" }] }, configOptions: [select("model", "model", "provider/x", [{ name: "G", options: ["provider/x", "provider/y"] }, "z"])] } },
  { name: "two model options", response: { models: { availableModels: [{ modelId: "a" }] }, configOptions: [select("m1", "model", "a", ["a"]), select("m2", "model", "a", ["a"])] } },
  { name: "listed with meta efforts + model option", response: { models: { availableModels: [{ modelId: "a", _meta: { reasoningEfforts: [{ value: "low" }] } }] }, configOptions: [select("model", "model", "q", ["q"])] } },
  { name: "custom effort categories", effortCategories: ["thought_level", "thinking"], response: { configOptions: [select("model", "model", "a", ["a"]), select("t", "thinking", "max", ["low", "max", "ultra"])] } },
  { name: "custom effort category with non effort values", effortCategories: ["thought_level", "thinking"], response: { configOptions: [select("model", "model", "a", ["a"]), select("t", "thinking", "x", ["x", "y"])] } },
  { name: "currentModelId blank", response: { models: { currentModelId: "   ", availableModels: [{ modelId: "a" }] } } },
  { name: "default effort not supported", response: { models: { availableModels: [{ modelId: "a", _meta: { reasoningEffort: "ultra", reasoningEfforts: [{ value: "low" }, { value: "medium" }] } }] } } },
  { name: "supportsReasoningEffort false", response: { models: { availableModels: [{ modelId: "a", _meta: { supportsReasoningEffort: false, reasoningEffort: "high" } }] }, configOptions: [select("e", "thought_level", "high", ["low", "high"])] } },
];

const settingsCases: Array<{ name: string; options: any[]; effortCategories?: string[] }> = [
  { name: "mixed", options: [
    select("model", "model", "a", ["a"]), select("e", "thought_level", "low", ["low"]), select("mode", "mode", "x", ["x"]),
    boolOpt("verbose", "Verbose", "output", "More output"), boolOpt("web", "Web search"),
    select("style", "tone", "calm", [{ name: "Group A", options: ["calm", "wild"] }, "plain"]),
    boolOpt("yolo", "Auto approve"), boolOpt("apiKey", "API Key"), select("sandbox", undefined, "on", ["on", "off"]),
    select("perm", "behavior", "x", ["x", "allowAll"]), boolOpt("camelAccess", "someAccessLevel"),
    select("fmt", "format", "md", ["md", "Bypass checks"]),
    boolOpt("auto_execute", "Run"), boolOpt("trusted", "Trusted"),
  ] },
  { name: "effort category extra", effortCategories: ["thought_level", "thinking"], options: [select("t", "thinking", "high", ["low", "high"]), select("t2", "thinking", "x", ["x", "y"])] },
  { name: "empty", options: [] },
];

const slash = [
  { name: "mixed", value: [
    { name: "/review", description: " Review code ", input: { hint: " <file> " } },
    { name: "//deep", description: 5 }, { name: "  " }, { name: "a\u0007b" }, "x", null, { name: "review", description: "dup" },
    { name: "n".repeat(201) }, { name: "x".repeat(200), description: "d".repeat(2100), input: { hint: "h".repeat(401) } },
    { name: "tab\tin" }, { name: "line\u2028sep" }, { name: "ünï/cøde", input: "no" },
  ] },
  { name: "not array", value: { name: "x" } },
  { name: "limit", value: Array.from({ length: 2005 }, (_, i) => ({ name: `c${i}` })) },
];

const errors: Array<{ name: string; code: number; message: string; data?: unknown }> = [
  { name: "plain", code: -32603, message: "Internal error" },
  { name: "cline", code: -32603, message: "x", data: { details: "session not found: s1" } },
  { name: "cline other", code: -32603, message: "x", data: { details: "session not found: s2" } },
  { name: "hermes not_found", code: -32603, message: "x", data: { details: "not_found" } },
  { name: "hermes busy", code: -32603, message: "x", data: { details: "session_busy" } },
  { name: "hermes conflict", code: -32603, message: "x", data: { details: "revision_conflict" } },
  { name: "hermes invalid", code: -32603, message: "x", data: { details: "invalid_params" } },
  { name: "hermes gateway", code: -32603, message: "x", data: { details: "Gateway disconnected (3)" } },
  { name: "hermes gateway mid", code: -32603, message: "x", data: { details: "the Gateway disconnected" } },
  { name: "hermes admitted", code: -32603, message: "x", data: { details: "admitted_turn_failed", failure_reason: "rate_limit" } },
  { name: "hermes admitted auth", code: -32603, message: "x", data: { details: "admitted_turn_failed", failure_reason: "auth_permanent" } },
  { name: "hermes admitted no reason", code: -32603, message: "x", data: { details: "admitted_turn_failed" } },
  { name: "cursor", code: -32602, message: "x", data: { message: 'Session "s1" not found' } },
  { name: "cursor init", code: -32603, message: "x", data: { message: "Failed to initialize session services" } },
  { name: "cursor stream", code: -32603, message: "RetriableError: [unavailable] boom" },
  { name: "cursor stream data", code: -32603, message: "x", data: "RetriableError: [canceled] gone" },
  { name: "kimi", code: -32602, message: "x", data: { session_id: "Session not found" } },
  { name: "kimi stale", code: -32600, message: "x", data: { code: "session.stale" } },
  { name: "kimi config", code: -32603, message: "x", data: { details: "write failed config.toml" } },
  { name: "devin", code: -32016, message: "x", data: { "cognition.ai/errorKind": "session_not_found" } },
  { name: "devin other", code: -32016, message: "x", data: { "cognition.ai/errorKind": "other" } },
  { name: "mistral", code: -32602, message: "x", data: { session_id: "s1" } },
  { name: "mistral config", code: -32602, message: "cannot write config file here" },
  { name: "omp", code: -32603, message: "x", data: { details: "Unsupported ACP session: s1" } },
  { name: "gemini msg", code: -32602, message: "Session not found: s1" },
  { name: "gemini details", code: -32603, message: "x", data: { details: 'Invalid session identifier "s1" given' } },
  { name: "active", code: -32602, message: "The Session is already active" },
  { name: "opencode starting", code: -32603, message: "x", data: { errorName: "ServiceUnavailableError" } },
  { name: "opencode internal", code: -32603, message: "Internal error: Internal service failure" },
  { name: "copilot plan", code: -32603, message: "You have exceeded your monthly quota" },
  { name: "copilot plan data", code: -32603, message: "x", data: { why: "Add a payment method to continue" } },
  { name: "auth", code: -32000, message: "Authentication required" },
];

const flavors: Record<string, AcpFlavor> = {
  default: DEFAULT_ACP_FLAVOR, cline: CLINE_ACP_FLAVOR, copilot: COPILOT_ACP_FLAVOR, grok: GROK_ACP_FLAVOR,
  hermes: HERMES_ACP_FLAVOR, cursor: CURSOR_ACP_FLAVOR, kimi: KIMI_ACP_FLAVOR, devin: DEVIN_ACP_FLAVOR,
  mistral: MISTRAL_ACP_FLAVOR, opencode: OPENCODE_ACP_FLAVOR,
  "custom:unknown": customAgentFlavor("my-agent"), "custom:omp": customAgentFlavor("C:\\bin\\OMP.exe"),
  "custom:hermes": customAgentFlavor("/usr/bin/hermes"), "custom:kimi": customAgentFlavor("kimi.cmd"),
  "custom:kiro-cli": customAgentFlavor("kiro-cli"), "custom:path": customAgentFlavor("/a/b/omp"),
};
const flavorNames = Object.keys(flavors);
const flavorCommands: Record<string, string> = {
  "custom:unknown": "my-agent", "custom:omp": "C:\\bin\\OMP.exe", "custom:hermes": "/usr/bin/hermes",
  "custom:kimi": "kimi.cmd", "custom:kiro-cli": "kiro-cli", "custom:path": "/a/b/omp",
};
const FLAGS = ["authRequiredSignsOut","keepModelsOnRefreshFailure","processWideModel","setsConfigOnlyOnChange","closeKeepsSession","sessionProcesses","modelsLoadWithSession","cancelLocallyThenResume","interruptToolsOnStop","streamAnswerBeforePromptReturns","thoughtsInsideAnswer","promptOpenForBackgroundTasks","unsentBackgroundTurns","wakesAfterPromptEnds","restartNoticeOnReload","messagePerId","resendsAnswer","childSessionUpdates","mcpServersPerDirectory","mcpServersLoadWithSession","mcpToolsFixedAtStart","catalogAsMcpTools","compactsItself","reopenKeepsPrompts","mcpCallInputNamesServer","bridgeToolsWithoutCard","workspaceAsAdditionalDirectory","relayStdioMcpServers"] as const;
const VALUES = ["modelConfigId","probeCloseDelayMs","effortCategories","promptMediaBase64Bytes","sessionProcessesBefore","steerByPromptSince","steerByPromptCapability","turnStallMs","openToolStallMs","silentTurnLimitMs","subagentTools","mcpConnectLimitMs","mcpServerLimit","mcpToolCallLimitMs","contextCompaction","contextCompaction","selfWakeTools","clientMeta","clientInfo","sessionMeta","mcpListLimit","contextCompaction"] as const;
const REGEXES = ["failureReport","emptyAnswerError","noiseChunk","signInLostChunk","planUsedUpChunk","connectionLostChunk","approvedEditSweep","selfWakeTools"] as const;

const regexSamples = [
  "Add a payment method to continue", "  Add a payment method to continue.  ", "Error: You have exceeded your monthly quota for x", "Upgrade your plan to continue",
  "\n\nUpgrade your plan to continue", "\n\nPlease sign in to continue", "\n\nError: [unauthenticated] Backend rejected authentication. retry",
  "  Error: WritableIterable is closed ", "Error: TypeError: WritableIterable is closed", "Error: RetriableError: [unavailable] boom\n",
  "empty response from model", "The model ended its turn without a response", "Oops\n\nProvider said: rate limit hit\nrest", "no match",
  "Error: RetriableError: [aborted] x", "ordinary text", "unknown_execution", "(nothing was submitted)",
];

const flavorCases = flavorNames.map((flavor) => {
  const f = flavors[flavor]!;
  const out: Record<string, unknown> = { flavor, command: flavorCommands[flavor] ?? null };
  out.flags = Object.fromEntries(FLAGS.map((k) => [k, (f as any)[k] ?? null]));
  out.values = Object.fromEntries([...new Set(VALUES)].map((k) => [k, (f as any)[k] === undefined ? null : (f as any)[k] instanceof RegExp ? undefined : (f as any)[k]]).filter(([, v]) => v !== undefined));
  out.regexes = Object.fromEntries(REGEXES.flatMap((k) => ((f as any)[k] instanceof RegExp ? [[k, regexSamples.map((s) => (f as any)[k].test(s))]] : [[k, null]])));
  out.errors = errors.map((e) => {
    const err = new RequestError(e.code, e.message, e.data);
    const call = (fn: any, ...a: any[]) => (typeof fn === "function" ? fn.call(f, err, ...a) : undefined);
    const r: Record<string, unknown> = { name: e.name };
    for (const k of ["sessionNotFound"]) r[k] = call((f as any)[k], "s1") ?? null;
    for (const k of ["refusesUntilRestart","lostServerUntilRestart","serverLost","sessionBusy","sessionStillActive","configConflict","staleSession","stillStarting","modelSetUnsaved","configSetUnsaved"]) {
      const fn = (f as any)[k];
      r[k] = typeof fn === "function" ? fn(err) : null;
    }
    r.signInUnusable = typeof f.signInUnusable === "function" ? f.signInUnusable(err) : null;
    r.failureCause = typeof f.failureCause === "function" ? f.failureCause(err, "") : null;
    return r;
  });
  out.lostTurns = f.lostTurns ? { refusal: regexSamples.map((s) => [f.lostTurns!.refusal.test(s), f.lostTurns!.unsent.test(s)]), discard: f.lostTurns.discard("s9") } : null;
  out.promptRun = typeof f.promptRun === "function" ? [{ _meta: { "cognition.ai/userMessageId": "u1" } }, { _meta: { "cognition.ai/userMessageId": 3 } }, {}].map((r) => f.promptRun!(r as any) ?? null) : null;
  out.promptUsage = typeof f.promptUsage === "function" ? [{ _meta: { usage: { in: 1 } } }, { _meta: { usage: 3 } }, {}].map((r) => f.promptUsage!(r as any)) : null;
  out.loadInsteadOfResume = f.loadInsteadOfResume ? [{ modes: null }, { modes: { a: 1 } }, {}].map((r) => f.loadInsteadOfResume!.missing(r as any)) : null;
  out.unsentTaskTurns = f.unsentTaskTurns ? [["12:abc", { run_in_background: true }], ["12:abc", { task_id: "t" }], ["12:abc", { x: 1 }], ["abc", { run_in_background: true }], ["1:", null]].map(([id, input]: any) => [f.unsentTaskTurns!.startsTask(id, input), f.unsentTaskTurns!.toolCallKey(id)]) : null;
  const notifications: Array<[string, any]> = [
    ["x.ai/session_notification", { sessionId: "s", update: { sessionUpdate: "retry_state", type: "retrying", error_type: "http", attempt: 2, max_retries: 5 } }],
    ["_x.ai/session_notification", { sessionId: "s", update: { sessionUpdate: "retry_state", type: "retrying", error_type: "api", attempt: 1, max_retries: 3 } }],
    ["x.ai/session_notification", { sessionId: "s", update: { sessionUpdate: "retry_state", type: "retrying", error_type: "weird", attempt: 1, max_retries: 3 } }],
    ["x.ai/session_notification", { sessionId: 4, update: { sessionUpdate: "retry_state", type: "retrying", error_type: "http", attempt: 1, max_retries: 3 } }],
    ["x.ai/mcp/server_status", { sessionId: "s", name: "fs", status: "unavailable", reason: "handshake_failed", detail: " bad " }],
    ["x.ai/mcp/server_status", { sessionId: "s", name: "fs", status: "unavailable", reason: "handshake_failed" }],
    ["x.ai/mcp/server_status", { sessionId: "s", name: "fs", status: "ok", reason: "handshake_failed" }],
    ["github.com/copilot/sessionEvent", { sessionId: "s", type: "session.error", data: { message: "boom" } }],
    ["_github.com/copilot/sessionEvent", { sessionId: "s", type: "session.info", data: { infoType: "model_retry", message: "again" } }],
    ["github.com/copilot/sessionEvent", { sessionId: "s", type: "session.info", data: { infoType: "other", message: "again" } }],
    ["github.com/copilot/sessionEvent", { sessionId: "s", agentId: "a", type: "session.error", data: { message: "boom" } }],
    ["github.com/copilot/sessionEvent", { sessionId: "s", type: "session.error", data: {} }],
  ];
  out.notifications = notifications.map(([method, params]) => ({
    method, params,
    retryNotice: f.retryNotice ? f.retryNotice(method, params) : null,
    mcpServerFailure: f.mcpServerFailure ? f.mcpServerFailure(method, params) : null,
    replyEvent: f.replyEvent ? f.replyEvent(method, params) : null,
  }));
  const updates = [
    { sessionUpdate: "session_info_update", _meta: { "opencode/retry": { attempt: 3, error: { type: "provider.transport" } } } },
    { sessionUpdate: "session_info_update", _meta: { "opencode/retry": { attempt: 0, error: { type: "provider.timeout" } } } },
    { sessionUpdate: "session_info_update", _meta: { "opencode/retry": { attempt: 1, error: { type: "unknown_thing" } } } },
    { sessionUpdate: "session_info_update", _meta: { "opencode/retry": { attempt: 2, error: { type: "provider.internal", message: "Out of memory!" } } } },
    { sessionUpdate: "session_info_update", _meta: { "opencode/retry": { attempt: 4, error: { type: "provider.internal", message: "boom" } } } },
    { sessionUpdate: "session_info_update", _meta: { "opencode/retry": { attempt: "4", error: { type: "provider.internal" } } } },
    { sessionUpdate: "agent_message_chunk", _meta: {} },
  ];
  out.retryUpdate = f.retryUpdate ? updates.map((u) => f.retryUpdate!(u as any)) : null;
  return out;
});

// Flavor message functions that need English text (turnFailure / emptyAnswerFailure).
const details = ["plain", "Add a payment method to continue", "x missing_finish_reason y", '"thinking.type.enabled" is not supported for this model', "exceeded your monthly quota"];
const messageCases = flavorNames.map((flavor) => {
  const f = flavors[flavor]!;
  const redact = (t: string) => t;
  const turn = (error: unknown, detail: string) => (f.turnFailure ? f.turnFailure(error, detail, redact, () => {}, null, null, false, () => false, "Prov", () => null, () => false) : null);
  return {
    flavor,
    turnFailure: f.turnFailure ? [
      ...details.map((d) => turn(new Error("e"), d)),
      turn("refusal", "d"),
      turn(new RequestError(-32603, "m", { details: "admitted_turn_failed" }), "d"),
      turn(new RequestError(-32603, "m", { details: "Gateway disconnected" }), "d"),
      turn(new RequestError(-32603, "m", { details: "invalid_params" }), "d"),
      turn(new RequestError(-32603, "RetriableError: [aborted] z"), "d"),
    ] : null,
    emptyAnswer: f.emptyAnswerFailure ? [
      { reasoned: false, answered: false, showedPlanOrCompaction: false },
      { reasoned: false, answered: true, showedPlanOrCompaction: false },
      { reasoned: false, answered: false, showedPlanOrCompaction: true },
    ].map((t) => f.emptyAnswerFailure!(t, "Prov")) : null,
    noModelsAfterRetry: f.noModelsAfterRetry ? f.noModelsAfterRetry() : null,
    failureCause: f.failureCause ? [
      f.failureCause(new Error("x"), ""), f.failureCause("refusal", ""),
      f.failureCause(new RequestError(-32603, "m", { details: "admitted_turn_failed", failure_reason: "billing" }), ""),
      f.failureCause(new RequestError(-32603, "m", { details: "admitted_turn_failed", failure_reason: "timeout" }), ""),
      f.failureCause(new RequestError(-32603, "m", { details: "admitted_turn_failed", failure_reason: "overloaded" }), ""),
      f.failureCause(new RequestError(-32603, "You have exceeded your monthly quota"), ""),
      f.failureCause(new RequestError(-32603, "RetriableError: [unavailable] z"), ""),
    ] : null,
  };
});

// user question / plan approval replies
const replies = {
  userQuestions: GROK_ACP_FLAVOR.userQuestions!.reply(
    [{ id: "q1", question: "Which?" }, { id: "q2", question: "Two?" }, { id: "q3", question: "None?" }],
    { q1: ["A"], q2: ["B", "C"], q3: [] },
  ),
  userQuestionsNone: GROK_ACP_FLAVOR.userQuestions!.reply([{ id: "q1", question: "Which?" }], {}),
  plan: ["", undefined, "Approve", "x"].map((a) => GROK_ACP_FLAVOR.planApproval!.reply([{ id: "p", question: "q" }], { p: a === undefined ? [] : [a] })),
};

const shown = ["short", "x".repeat(250), "é".repeat(199) + "😀😀", "😀".repeat(200), "😀".repeat(201), ""].map((text) => ({ text, out: shownFailureDetail(text) }));

const steers = [{}, { _meta: null }, { _meta: { steering: { supported: true } } }, { _meta: { steering: { supported: "yes" } } }, { _meta: { steering: true } }, { _meta: {} }]
  .map((init) => ({ init, steers: acpSessionSteers(init as any) }));

const stubConfiguration = new AcpConfiguration({ provider: "acp", requestTimeoutMs: 1 } as any);

const out = {
  models: setups.map((s) => ({
    name: s.name, response: s.response, effortCategories: s.effortCategories ?? null,
    models: modelsFromSessionSetup(s.response, s.effortCategories).map(model),
    current: currentModelFromSessionSetup(s.response),
  })),
  settings: settingsCases.map((s) => ({
    name: s.name, options: s.options, effortCategories: s.effortCategories ?? null,
    snapshot: (s.effortCategories ? new AcpConfiguration({ provider: "acp", requestTimeoutMs: 1, effortCategories: s.effortCategories } as any) : stubConfiguration).sessionSettings(s.options),
  })),
  slash: slash.map((s) => {
    const rows = decodeAcpAvailableCommands(s.value);
    return s.name === "limit" ? { name: s.name, generate: 2005, rows: { count: rows.length, first: rows[0]?.name, last: rows.at(-1)?.name } } : { name: s.name, value: s.value, rows };
  }),
  regexSamples, errors, flavors: flavorCases, messages: messageCases, replies, shown, steers,
  openCode: errors.map((e) => { const err = new RequestError(e.code, e.message, e.data); return { name: e.name, starting: isOpenCodeStarting(err), internal: isOpenCodeInternalFailure(err) }; }),
};
writeFileSync(resolve(import.meta.dir, "../fixtures/acp-helpers.cases.json"), `${JSON.stringify(out)}\n`);
console.log("wrote", out.models.length, "models,", out.flavors.length, "flavors");
