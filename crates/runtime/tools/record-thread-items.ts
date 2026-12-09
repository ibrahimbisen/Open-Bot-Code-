// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/thread-items.json from the real thread-items.ts and trace-step-facts.ts, and writes
// src/data/thread-items.json (the built-in tool catalog names and the English texts the functions use). The real home
// directory becomes /home/tester in the fixture. Run from the repo root:  bun crates/runtime/tools/record-thread-items.ts
import { homedir } from "node:os";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { sourceText } from "@codebot/i18n/source";
import { redactText } from "@codebot/logging";
import { mergeTraceTargets, traceStepFacts } from "../../../src/backend/agent/trace-step-facts";
import {
  codeBotTool,
  isToolItem,
  toThreadItem,
  toolActivity,
  toolCallName,
  toolFailed,
  toolFailureText,
  toolProgressText,
  toolResultText,
  toolTraceDetail,
  toolUsage,
} from "../../../src/backend/agent/thread-items";
import { BUILTIN_TOOL_CATALOG } from "../../../src/backend/agent/tool-catalog";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });
const HOME = homedir();
const fixHome = (text: string) => text.split(HOME).join("/home/tester").split(HOME.split("/").pop()!).join("tester");

const KEYS = [
  "status.agent.toolResultReviewing", "status.agent.toolStepFailed", "status.computerUse.progressDeciding", "status.computerUse.progressActing",
  "status.agent.memoriesSearching", "status.agent.chatsSearching", "status.agent.memoriesUpdating", "status.agent.backdropSetting",
  "status.agent.skillReading", "status.agent.feedbackSending", "status.agent.feedbackWithdrawing", "status.agent.screenCaptureReviewing",
  "status.agent.screenCaptureProgress", "status.agent.browserReviewing", "status.agent.browserOpening", "status.agent.browserReading",
  "status.agent.browserClicking", "status.agent.browserTyping", "status.agent.browserActing", "status.agent.sourcesReviewing",
  "status.agent.sourcesSearching", "status.agent.informationReviewing", "status.agent.informationGathering", "status.agent.workReviewing",
  "status.agent.workChecking", "status.agent.changesReviewing", "status.agent.changesMaking", "status.agent.agentResponseReviewing",
  "status.agent.agentCoordinating", "status.agent.commandRunningUnnamed", "status.agent.toolStepWorking",
];
const texts: Record<string, string> = Object.fromEntries(KEYS.map((k) => [k, sourceText(k as never)]));
texts["status.agent.skillUsing"] = sourceText("status.agent.skillUsing" as never, { name: "{name}" } as never);
writeFileSync(
  join(here, "..", "src", "data", "thread-items.json"),
  `${JSON.stringify({ catalog: BUILTIN_TOOL_CATALOG.map((e) => ({ name: e.name, namespace: e.namespace, tool: e.tool })), texts })}\n`,
);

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

const catalogNames = BUILTIN_TOOL_CATALOG.map((e) => e.name);
const browserTools = BUILTIN_TOOL_CATALOG.filter((e) => e.namespace === "codebot_browser");
const SECRETS = ["sk-ant-api03-" + "x".repeat(40), "password=hunter2", "ghp_" + "G".repeat(36), "https://user:pw12345@host.example/a", "Bearer abcdefghijklmnop"];
const resultTexts = ["ok", "  padded  ", "", "line1\nline2", "x".repeat(300), "z".repeat(520), "日本語", "\u{1F600}".repeat(260), ...SECRETS.map((s) => `failed with ${s} here`)];
const types = ["commandExecution", "fileChange", "imageView", "webSearch", "imageGeneration", "image_generation_call", "videoGeneration", "collabAgentToolCall", "mcpToolCall", "dynamicToolCall", "dynamicToolCall", "toolCall", "toolCall", "toolCall", "agentMessage", "computerAction", "userMessage", "ToolCallThing", "reasoning"];
const toolNames = ["Bash", "Read", "Glob", "Edit", "WebSearch", "WebFetch", "Task", "Skill", "mcp__codebot__remember", "mcp__codebot__send_message", "mcp__a__b", "mcp__a__b__c", "mcp__codebot_browser__open", "grep", "bash", "powershell", "read", "edit", "tool_call", "mcp__codebot__tool_call", "search_memories", "history_read", "capture_screen", "execute", "x", ""];

function resultTree(r: () => number, depth = 0): any {
  const k = r();
  if (depth === 0 && r() < 0.05) return pick(r, ["y".repeat(8100), "Y".repeat(8100) + "\u{1F600}"]);
  if (depth > 5 || k < 0.35) return pick(r, resultTexts);
  if (k < 0.55) return Array.from({ length: Math.floor(r() * 3) }, () => resultTree(r, depth + 1));
  if (k < 0.65) return pick(r, [5, null, true]);
  const o: any = {};
  for (const key of ["error", "aggregatedOutput", "stderr", "message", "output", "text", "content", "contentItems", "result", "other"]) if (r() < 0.2) o[key] = resultTree(r, depth + 1);
  return o;
}

function makeItem(r: () => number): any {
  const item: any = { type: pick(r, types) };
  const set = (k: string, v: any) => v !== undefined && (item[k] = v);
  if (item.type === "reasoning") {
    set("id", maybe(r, 0.6, () => `id${Math.floor(r() * 9)}`));
    set("summary", maybe(r, 0.5, () => pick(r, [["a", "b"], [], ["x", 1]])));
    set("content", maybe(r, 0.5, () => pick(r, [["c1", "c2"], [], "str"])));
    return item;
  }
  set("status", maybe(r, 0.6, () => pick(r, ["completed", "failed", "declined", "inProgress"])));
  set("exitCode", maybe(r, 0.3, () => pick(r, [0, 1, 127, "1", null])));
  set("name", maybe(r, 0.5, () => pick(r, toolNames)));
  set("tool", maybe(r, 0.4, () => pick(r, [...toolNames, "remember", "send_message", "web_search", "open", "click", "snapshot", "list_tabs", "unknown_browser"])));
  set("namespace", maybe(r, 0.35, () => pick(r, ["codebot", "codebot_browser", "other", null, ""])));
  set("server", maybe(r, 0.3, () => pick(r, ["codebot", "computer_use", "srv", ""])));
  set("toolKind", maybe(r, 0.25, () => pick(r, ["execute", "read", "search", "edit", "delete", "move", "fetch", "think", ""])));
  set("title", maybe(r, 0.3, () => pick(r, ["Run mcp_codebot_tool_call", "Run mcp_x_y?", "Run mcp_codebot_remember", "Reading file", "capture_screen thing", ""])));
  set("skill", maybe(r, 0.2, () => pick(r, ["deploys", ""])));
  set("description", maybe(r, 0.25, () => pick(r, ["Run the tests", "  ", "uses " + SECRETS[1], ""])));
  set("command", maybe(r, 0.35, () => pick(r, ["ls -la", "git status", "cat x | head", "echo " + SECRETS[2], "bash -lc 'rg foo'", ""])));
  set("query", maybe(r, 0.25, () => pick(r, ["react", "a b", ""])));
  set("pattern", maybe(r, 0.15, () => pick(r, ["*.ts", ""])));
  set("url", maybe(r, 0.2, () => pick(r, ["https://example.com/a", "http://sub.host.io:81/", "ftp://nope", "not a url", "HTTPS://UPPER.COM", "https://bücher.example/", "https://[::1]/", ""])));
  set("path", maybe(r, 0.25, () => pick(r, [`${HOME}/a.ts`, "/etc/x", "rel.md", ""])));
  if (r() < 0.3) set("changes", Array.from({ length: Math.floor(r() * 3) }, () => pick(r, [{ path: "a.ts" }, { path: "" }, {}, { path: 5 }, "s", { path: "b/c.md" }])));
  if (r() < 0.25) set("commandActions", Array.from({ length: Math.floor(r() * 3) }, () => pick(r, [{ type: "read", path: "f.txt" }, { type: "search", query: "q" }, { type: "listFiles", name: "d" }, { type: "read", name: "n.md" }, { type: "other" }, 5, null, {}])));
  const argKind = r();
  const bridgedName = pick(r, [...catalogNames, "codebot.remember", "mcp__codebot__send_message", " codebot.web_search ", "other.x", "codebot_browser.open", "weird name"]);
  if (argKind < 0.3) {
    const inner: any = pick(r, [{ query: "q" }, { recipientAgentIds: ["a", "b", "", "x".repeat(200)] }, { url: "https://example.org/p" }, { message: "hi" }, {}]);
    set("name", pick(r, ["tool_call", "mcp__codebot__tool_call"]));
    set("tool", maybe(r, 0.4, () => "tool_call"));
    item.arguments = { ...(r() < 0.7 ? { name: bridgedName } : { tool: bridgedName }), ...(r() < 0.8 ? { arguments: inner } : {}) };
    if (r() < 0.2) item.arguments.arguments = JSON.stringify(inner);
  } else if (argKind < 0.5) {
    item.arguments = pick(r, [{ ServerName: "codebot", ToolName: "remember" }, { ServerName: "codebot_browser", ToolName: "open", Arguments: { url: "https://x.y" } }, { name: bridgedName }, { tool: "send_message", recipientAgentIds: ["z"] }, { url: "https://u.example/" }, { query: "aq" }, JSON.stringify({ recipientAgentIds: ["q"] }), "not json", { ServerName: "codebot", ToolName: "tool_call", Arguments: { name: bridgedName } }]);
  }
  if (r() < 0.4) {
    for (const key of ["error", "aggregatedOutput", "stderr", "message", "output", "text", "content", "contentItems", "result"]) if (r() < 0.18) item[key] = resultTree(r);
  }
  return item;
}

const cases: any[] = [];
for (let seed = 1; seed <= 380; seed++) {
  const r = rng(seed * 17);
  const item = makeItem(r);
  const filePaths = r() < 0.25 ? pick(r, [["a.ts", 5, "b.ts"], [], ["z"], [null]]) : [];
  const upper = (s: string) => `<${s}>`;
  const c: any = {
    item,
    filePaths,
    thread: item.type === "reasoning" || r() < 0.5 ? toThreadItem(item) : null,
    usage: toolUsage(item),
    codeBot: codeBotTool(item),
    detail: toolTraceDetail(item),
    failed: toolFailed(item),
    isTool: isToolItem(item),
    callName: toolCallName(item),
    failure: toolFailureText(item, redactText),
    result: toolResultText(item, redactText),
    progress: [toolProgressText(item, false), toolProgressText(item, true)],
    activity: [toolActivity(item, false), toolActivity(item, true)],
    facts: traceStepFacts(item, filePaths),
  };
  c.thread = toThreadItem(item as never);
  cases.push(c);
}
const merges: any[] = [];
for (let seed = 1; seed <= 200; seed++) {
  const r = rng(seed * 53);
  const known = r() < 0.3 ? undefined : Array.from({ length: Math.floor(r() * 18) }, (_, i) => `k${i}`);
  const added = Array.from({ length: Math.floor(r() * 20) }, () => pick(r, ["  a  ", "a", "b", "", "   ", "k1", "x".repeat(700), SECRETS[0], SECRETS[3], "\u{1F600}".repeat(260), "tok " + SECRETS[2]]));
  merges.push({ known: known ?? null, added, result: mergeTraceTargets(known, added) });
}
writeFileSync(join(out, "thread-items.json"), `${fixHome(JSON.stringify({ cases, merges }))}\n`);
const count = (f: (c: any) => boolean) => cases.filter(f).length;
console.log(JSON.stringify({ cases: cases.length, usage: count((c) => c.usage), codeBot: count((c) => c.codeBot), failure: count((c) => c.failure), result: count((c) => c.result), progressNull: count((c) => c.progress[0] === null), traceBrowsing: count((c) => c.facts.activity === "browsing"), thread: count((c) => c.thread) }));
