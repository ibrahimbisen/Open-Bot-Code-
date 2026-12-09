// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/attention-prompts.json from the real prompts.ts, plan-approval.ts and runtime-snapshot.ts
// helpers. Run from the repo root:  bun crates/runtime/tools/record-attention-prompts.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { decodeSharedLocationAnswer } from "@codebot/contracts/team-protocol/ui-block-location-v1";
import { planApprovalQuestion } from "../../../src/backend/agent/plan-approval";
import * as prompts from "../../../src/backend/agent/prompts";
import { compactRuntimeApproval, compactRuntimeQuestion } from "../../../src/backend/agent/runtime-snapshot";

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
const maybe = <T>(r: () => number, p: number, v: () => T): T | undefined => (r() < p ? v() : undefined);
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u;
const wellFormed = (v: unknown) => JSON.stringify(v ?? null) !== undefined && !/\\ud[89ab][0-9a-f]{2}(?!\\ud[c-f])/iu.test(JSON.stringify(v ?? null));
const norm = (v: any): any => JSON.parse(JSON.stringify(v ?? null), (_k, x) => (typeof x === "string" && UUID.test(x) ? "<uuid>" : x));

const WORDS = ["Pick one", "", "  ", "日本語", "x", "ünï", "emoji \u{1F600} ok", "line\nbreak", "tab\there"];
// A random id that the code made up becomes <uuid1>, <uuid2>, ... in order of the built questions.
const numberedUuids = (built: any[], value: any): any => {
  let json = JSON.stringify(value ?? null);
  built.filter((q) => UUID.test(q.id)).forEach((q, i) => {
    json = json.split(q.id).join(`<uuid${i + 1}>`);
  });
  return JSON.parse(json);
};
const text = (r: () => number) => (r() < 0.04 ? pick(r, ["a".repeat(130), "q".repeat(2001), "q".repeat(2000)]) : pick(r, WORDS));
const section = <I, O>(list: { input: I; result: O }[], input: I, fn: () => O) => {
  const result = norm(fn());
  if (wellFormed(result)) list.push({ input, result });
};

// planApprovalQuestion
const plans: any[] = [];
for (const planText of [undefined, null, 5, {}, "", "   ", "A plan", "  padded plan \n", "x".repeat(1999), "x".repeat(2000), "x".repeat(2001), "x".repeat(2500), `${"é".repeat(1999)}tail`, "日".repeat(2100), `${" ".repeat(10)}${"y".repeat(2005)}`])
  section(plans, { planText }, () => planApprovalQuestion(planText));

// prompt questions
const questions: any[] = [];
const bundles: any[] = [];
const rawQuestion = (r: () => number) => {
  const q: any = {};
  if (r() < 0.75) q.id = pick(r, ["a", "q1", "", "x".repeat(128), "x".repeat(129), "same", "same"]);
  if (r() < 0.7) q.header = pick(r, ["Header", "", "h".repeat(121), "h".repeat(120)]);
  if (r() < 0.8) q.question = text(r);
  if (r() < 0.3) q.detail = pick(r, ["  detail  ", "", "   ", "d".repeat(2100), "ok"]);
  if (r() < 0.2) q.isSecret = pick(r, [true, false, "true", 1]);
  if (r() < 0.2) q.multiSelect = pick(r, [true, false, "yes"]);
  if (r() < 0.6)
    q.options = pick(r, [
      null,
      [],
      [{ label: "A", description: "a" }],
      Array.from({ length: Math.floor(r() * 8) }, () => ({ label: pick(r, ["L", "", "l".repeat(121), "Option"]), description: pick(r, ["", "d", "z".repeat(2001)]) })),
      [5, null, { label: 3 }, { description: "only" }],
    ]);
  return q;
};
for (let seed = 1; seed <= 90; seed++) {
  const r = rng(seed * 13);
  const n = pick(r, [0, 1, 1, 2, 3, 4, 4, 2, 33]);
  const params = r() < 0.05 ? pick(r, [null, 5, "text", { questions: "text" }, {}]) : { questions: Array.from({ length: n }, () => (r() < 0.05 ? pick(r, [null, 5, "s"]) : rawQuestion(r))) };
  const built = prompts.promptQuestions(params);
  const answers = Object.fromEntries(built.filter(() => r() < 0.6).map((q) => [q.id, Array.from({ length: Math.floor(r() * 3) }, () => pick(r, ["yes", "no", "a, b", "日本"]))]));
  const resolution = prompts.promptResolution(built, answers);
  bundles.push(numberedUuids(built, {
    params, answers, built, problem: prompts.promptQuestionsProblem(built), valid: prompts.validPromptQuestions(built), resolution,
    textBlank: prompts.questionPromptText(built, null), textAnswered: prompts.questionPromptText(built, resolution), late: prompts.lateAnswerText(built, answers),
  }));
}
section(questions, { kind: "promptResolution", questions: [], answers: {} }, () => prompts.promptResolution([], {}));
section(questions, { kind: "promptQuestionsProblem", questions: [] }, () => prompts.promptQuestionsProblem([]));

// elicitation
const elicit: any[] = [];
const elicitBundles: any[] = [];
const property = (r: () => number) => {
  const p: any = {};
  p.type = pick(r, ["string", "number", "integer", "boolean", "array", undefined]);
  if (r() < 0.5) p.title = pick(r, ["Title", "API Key", "Password", "t".repeat(130), "Nom"]);
  if (r() < 0.5) p.description = pick(r, ["Describe it", "", "plain", "plain", r() < 0.1 ? "x".repeat(2100) : "short"]);
  if (r() < 0.2) p.oneOf = pick(r, [[], [{ const: "a", title: "Alpha", description: "first" }, { const: "b" }, { const: "", title: "none" }, 5], Array.from({ length: 7 }, (_, i) => ({ const: `v${i}`, title: `Opt ${i}`, description: "d".repeat(i * 500) }))]);
  if (r() < 0.2) p.enum = pick(r, [["x", "y"], [], ["one", 2, "three", "q".repeat(130)]]);
  if (r() < 0.1) p.format = "password";
  if (r() < 0.1) p.writeOnly = pick(r, [true, false]);
  return p;
};
const URLS = ["https://example.com/login", "http://example.com/x", "https://user:pw@example.com/", "https://example.com:8443/a(b)`c`?q=1#f", "https://münchen.example/ü", "https://", "not a url", "", "https://[::1]/x", "https://EXAMPLE.com/A/../b", "https://example.com"];
const SERVERS = [undefined, "", "  ", "github", "codebot", "codebot_browser", "codebot_github", "CodeBot", "computer_use", "codex_apps", "codebot_codex_apps", "  spaced  ", "x".repeat(130)];
for (let seed = 1; seed <= 150; seed++) {
  const r = rng(7000 + seed);
  const mode = pick(r, [undefined, "form", "form", "openai/form", "url", "other"] as const);
  const props = pick(r, [undefined, {}, {}, { a: property(r) }, { a: property(r), b: property(r), c: 5, d: property(r) }, { password: property(r), "api-key": property(r) }]);
  const params: any = {};
  if (mode !== undefined) params.mode = mode;
  if (r() < 0.9) params.serverName = pick(r, SERVERS);
  if (r() < 0.8) params.message = pick(r, ["Allow it?", "  spaced  ", "", r() < 0.1 ? "m".repeat(2100) : "msg"]);
  if (props !== undefined || r() < 0.2) params.requestedSchema = props === undefined ? pick(r, [{}, null, 5]) : { properties: props, ...(r() < 0.4 ? { required: pick(r, [["a"], ["a", "b"], ["zzz"], []]) } : {}) };
  if (r() < 0.5) params._meta = { ...(r() < 0.6 ? { persist: pick(r, [["always"], ["session"], "always", []]) } : {}), ...(r() < 0.5 ? { codex_approval_kind: pick(r, ["mcp_tool_call", "other"]) } : {}), ...(r() < 0.3 ? { _codex_apps: { connector_auth_failure: pick(r, [{ connector_name: " Slack " }, { connector_name: "" }, {}]) } } : {}) };
  if (mode === "url" || r() < 0.1) params.url = pick(r, URLS);
  const fields = props ? Object.keys(props) : [];
  const answers: any = {};
  for (const id of [...fields, "mcp-elicitation-decision"]) if (r() < 0.6) answers[id] = pick(r, [["Allow once"], ["Always allow"], ["Don't allow"], ["Continue"], ["Don't sign in"], ["yes"], ["No"], ["12"], ["a", "b"], [], [" 3.5 "], ["0x1f"], ["Alpha"], ["v2"], ["x"]]);
  elicitBundles.push(norm({
    params, answers, questions: prompts.mcpElicitationQuestions(params), declined: prompts.declinedMcpElicitationText(params), consent: prompts.mcpToolCallConsent(params),
    result: prompts.mcpElicitationResult(params, answers), fieldQuestions: prompts.elicitationFieldQuestions(params, "Subject"),
  }));
}
for (const answer of [" 12 ", "0x1f", "0X1F", "0b101", "0o17", "1e3", "1E3", "", "  ", "abc", "Infinity", "-Infinity", "NaN", "1_0", ".5", "5.", "-0", "+1", "1e", "e5", "٣", "1 2", "0x", "1.5e-3", "-.5e+2", "12abc", "9007199254740993", "1e400", " 5 ", "+0x10"]) {
  for (const type of ["number", "integer", "string", "boolean", "array"])
    section(elicit, { kind: "elicitationValue", property: { type }, answers: [answer, "second"] }, () => prompts.elicitationValue({ type } as any, [answer, "second"]));
}
section(elicit, { kind: "elicitationValue", property: null, answers: ["a"] }, () => prompts.elicitationValue(undefined, ["a"]));
section(elicit, { kind: "elicitationValue", property: null, answers: [] }, () => prompts.elicitationValue(undefined, []));
for (const a of ["yes", "YES", "True", "1", "0", "no", "y", " yes"]) section(elicit, { kind: "elicitationValue", property: { type: "boolean" }, answers: [a] }, () => prompts.elicitationValue({ type: "boolean" } as any, [a]));
for (const [id, p] of [["token", {}], ["x", { title: "API_KEY" }], ["x", { title: "ApiKey" }], ["x", { title: "api-key" }], ["secretly", {}], ["x", { format: "password" }], ["x", { writeOnly: true }], ["x", { writeOnly: "yes" }], ["plain", {}], ["x", { title: "Pass phrase" }], ["PassPhrase", {}], ["x", { title: "Credentials" }]] as const)
  section(elicit, { kind: "secretElicitationField", id, property: p }, () => prompts.secretElicitationField(id, p as any));
for (const [type, server, status, error, content] of [["mcpToolCall", "codex_apps", "failed", "Automatic approval review: need FULL ACCESS", []], ["mcpToolCall", "codex_apps", "failed", "other", [{ text: "automatic approval review needs full access" }]], ["mcpToolCall", "codex_apps", "completed", "automatic approval review full access", []], ["mcpToolCall", "x", "failed", "automatic approval review full access", []], ["other", "codex_apps", "failed", "automatic approval review full access", []], ["mcpToolCall", "codex_apps", "failed", undefined, [{ text: "automatic approval review" }, {}]]] as const) {
  const item: any = { type, server, status, ...(error === undefined ? {} : { error: { message: error } }), result: { content } };
  section(elicit, { kind: "codexAppNeedsAutoReview", item }, () => prompts.codexAppNeedsAutoReview(item));
}

// results and texts
const results: any[] = [];
for (const kind of ["dynamic-tool", "mcp-elicitation", "user-input", "ui-block"] as const) {
  section(results, { kind: "detachedPromptResult", responseKind: kind }, () => prompts.detachedPromptResult(kind));
  section(results, { kind: "expiredPromptResult", responseKind: kind }, () => prompts.expiredPromptResult(kind));
}
for (const kind of ["dynamic-tool", "user-input", "ui-block"] as const)
  for (const blockId of [undefined, "", "blk-1"])
    for (const note of [false, true]) section(results, { kind: "userMessagePromptResult", responseKind: kind, blockId, userInputNote: note }, () => prompts.userMessagePromptResult(kind, blockId, note));
for (const answers of [{}, { a: ["x"] }, { a: ["x", "y"], b: [] }]) section(results, { kind: "dynamicPromptResult", answers }, () => prompts.dynamicPromptResult(answers));
for (const [title, saved] of [["", null], ["", "Name"], ["Title", "Name"], ["Two\nlines", "N"], ["T", null]] as const) section(results, { kind: "vaultLateAnswerText", title, savedName: saved }, () => prompts.vaultLateAnswerText(title, saved));
const responses: any[] = [{ actionId: "go" }, { actionId: "edit_preview" }, { actionId: "go", values: { a: "1", b: true, c: ["x"] } }, { actionId: "_text", text: "hello" }];
for (const response of responses)
  for (const preview of [undefined, "", "edited text"]) section(results, { kind: "uiBlockPromptResult", outcome: { status: "answered", blockId: "b1", response, ...(preview === undefined ? {} : { preview }) } }, () => prompts.uiBlockPromptResult({ status: "answered", blockId: "b1", response, preview } as any));
for (const status of ["skipped", "expired"] as const) section(results, { kind: "uiBlockPromptResult", outcome: { status, blockId: "b2" } }, () => prompts.uiBlockPromptResult({ status, blockId: "b2" }));
for (const saved of [null, { name: "KEY", path: "/p/KEY", source: "vault" }, { name: "K", path: "/p/K" }, { name: "K", path: "/p/K", source: "" }, { name: "K", path: "/p/K", source: null }]) section(results, { kind: "apiKeyPromptResult", blockId: "b3", saved }, () => prompts.apiKeyPromptResult("b3", saved as any));
for (const saved of [null, { id: "i1", kind: "login", name: "Site" }]) section(results, { kind: "vaultPromptResult", blockId: "b4", saved }, () => prompts.vaultPromptResult("b4", saved as any));
const locations = [
  '{"latitude":10,"longitude":20,"accuracyMeters":5,"capturedAt":"2026-01-02T03:04:05.000Z"}', '{"latitude":10.5,"longitude":-20.25,"accuracyMeters":null,"capturedAt":"2026-01-02T03:04:05Z"}',
  '{"latitude":91,"longitude":20,"accuracyMeters":5,"capturedAt":"2026-01-02T03:04:05.000Z"}', '{"latitude":10,"longitude":20,"accuracyMeters":100001,"capturedAt":"2026-01-02T03:04:05.000Z"}',
  '{"latitude":10,"longitude":20,"accuracyMeters":-1,"capturedAt":"2026-01-02T03:04:05.000Z"}', '{"latitude":10,"longitude":20,"accuracyMeters":5,"capturedAt":"bogus"}',
  '{"latitude":10,"longitude":20,"accuracyMeters":5,"capturedAt":"2026-01-02"}', '{"latitude":10,"longitude":20,"accuracyMeters":5,"capturedAt":"2026-01-02T03:04:05+02:00"}',
  '{"latitude":10,"longitude":20,"accuracyMeters":5}', '{"latitude":"10","longitude":20,"accuracyMeters":5,"capturedAt":"2026-01-02"}', "not json", "[]", "null", "Lisbon, Portugal", "  ", "",
  '{"latitude":1e0,"longitude":2.0,"accuracyMeters":0,"capturedAt":"2026-12-31T23:59:59.999Z"}',
];
for (const text of locations) section(results, { kind: "decodeSharedLocationAnswer", text }, () => decodeSharedLocationAnswer(text));
for (const text of locations) for (const present of [true, false]) {
  const response = present ? { actionId: "submit", values: { location: text } } : null;
  section(results, { kind: "locationPromptResult", blockId: "b5", response }, () => prompts.locationPromptResult("b5", response as any));
}
for (const response of [{ actionId: "s", values: { location: 5 } }, { actionId: "s" }, { actionId: "s", values: {} }]) section(results, { kind: "locationPromptResult", blockId: "b6", response }, () => prompts.locationPromptResult("b6", response as any));

// takeover
const takeovers: any[] = [];
for (const decision of ["complete", "cancel"] as const)
  for (const vault of [undefined, "", "saved note"])
    for (const vaultSkipped of [undefined, "skipped note"])
      for (const signInMissing of [false, true])
        for (const userCancelled of [false, true])
          for (const secureInputFailed of [undefined, "", "reason"])
            section(takeovers, { kind: "browserTakeoverResult", decision, vault, vaultSkipped, signInMissing, userCancelled, secureInputFailed }, () => prompts.browserTakeoverResult(decision, vault, vaultSkipped, signInMissing, userCancelled, secureInputFailed));
for (const vault of [undefined, "v"]) for (const vaultSkipped of [undefined, "s"]) for (const signInMissing of [false, true]) for (const secureInputFailed of [undefined, "", "why"])
  section(takeovers, { kind: "browserTakeoverLateNotes", vault, vaultSkipped, signInMissing, secureInputFailed }, () => prompts.browserTakeoverLateNotes(vault, vaultSkipped, signInMissing, secureInputFailed));
section(takeovers, { kind: "browserTakeoverWaitingResult", tool: "request_takeover", tabId: "t1" }, () => prompts.browserTakeoverWaitingResult("request_takeover", "t1"));
section(takeovers, { kind: "browserTakeoverReleasedResult", tool: "submit_secret", tabId: 't"2' }, () => prompts.browserTakeoverReleasedResult("submit_secret", 't"2'));
section(takeovers, { kind: "browserTakeoverExpiredResult" }, () => prompts.browserTakeoverExpiredResult());
section(takeovers, { kind: "browserUserControlResult" }, () => prompts.browserUserControlResult());
section(takeovers, { kind: "browserTakeoverError", message: undefined }, () => prompts.browserTakeoverError());
section(takeovers, { kind: "browserTakeoverError", message: "custom" }, () => prompts.browserTakeoverError("custom"));
for (const params of [null, {}, { permissions: {} }, { permissions: { fileSystem: { read: ["/a", 5, "/b"], write: "x" }, network: { enabled: true } } }, { permissions: { fileSystem: { write: ["/w"] }, network: { enabled: "yes" } } }, { permissions: { network: 5 } }])
  section(takeovers, { kind: "approvalPermissions", params }, () => prompts.approvalPermissions(params));
for (const params of [null, 5, {}, { command: "ls -la" }, { command: ["ls", "-la"] }, { command: ["ls", 5] }, { command: [] }, { command: 5 }])
  section(takeovers, { kind: "commandText", params }, () => prompts.commandText(params));

// runtime snapshot
const snapshots: any[] = [];
for (let seed = 1; seed <= 120; seed++) {
  const r = rng(30000 + seed);
  const long = (n: number) => "p".repeat(n);
  const question: any = {
    id: pick(r, ["q1", "x"]), header: pick(r, ["H", long(81), long(200)]), question: pick(r, ["Q", long(240), long(241), long(500)]),
    ...(maybe(r, 0.4, () => pick(r, ["", "detail", long(300)])) === undefined ? {} : { detail: pick(r, ["", "detail", long(300)]) }),
    isSecret: pick(r, [true, false]), options: pick(r, [null, [], [{ label: "A", description: long(121) }, { label: "B", description: "" }]]),
    ...(r() < 0.3 ? { multiSelect: pick(r, [true, false]) } : {}),
  };
  section(snapshots, { kind: "compactRuntimeQuestion", question }, () => compactRuntimeQuestion(question));
  const approval: any = {
    requestId: pick(r, ["r1", 5]), agentId: "a1", threadId: "t1", turnId: "u1", kind: pick(r, ["command", "file-change", "permissions"]),
    command: pick(r, [null, "ls", long(240), long(241), long(900)]), cwd: pick(r, [null, "/x", long(250)]), reason: pick(r, [null, "why", long(300)]), grantRoot: pick(r, [null, "/root"]),
    permissions: pick(r, [null, { fileSystem: { read: [], write: [] }, network: false }, { fileSystem: { read: ["/a", "/b", "/c", "/d"], write: ["/w"] }, network: true }, { fileSystem: { read: [long(241)], write: [] }, network: false }, { fileSystem: { read: ["/a"], write: ["/1", "/2", "/3"] }, network: false }]),
  };
  section(snapshots, { kind: "compactRuntimeApproval", approval }, () => compactRuntimeApproval(approval));
}

writeFileSync(join(out, "attention-prompts.json"), `${JSON.stringify({ plans, questions, bundles, elicit, elicitBundles, results, takeovers, snapshots })}\n`);
console.log(`attention-prompts: ${plans.length} plans, ${bundles.length} question bundles, ${elicitBundles.length} elicit bundles, ${elicit.length} elicit, ${results.length} results, ${takeovers.length} takeovers, ${snapshots.length} snapshots`);
