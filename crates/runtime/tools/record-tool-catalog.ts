// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/tool-catalog.json from the real tool-catalog.ts and advanced-feature-gate.ts under many gate
// settings (advanced features, browser gate) and providers. Large outputs are stored as sha256 of their JSON text plus the
// length; small ones in full. Run from the repo root:  bun crates/runtime/tools/record-tool-catalog.ts
import { createHash } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { ADVANCED_FEATURE_IDS } from "@codebot/contracts/ipc";
import { z } from "zod";
import { advancedFeaturesKey, configureAdvancedFeatureGate, toolHiddenByAdvancedFeature } from "../../../src/backend/agent/advanced-feature-gate";
import { advertisedJsonSchema } from "../../../src/backend/agent/advertised-json-schema";
import { configureBrowserGate } from "../../../src/backend/agent/browser-gate";
import {
  BUILTIN_TOOL_CATALOG,
  browserToolsPrimer,
  claudeBridgedToolName,
  deferredCall,
  deferredCallArgumentsError,
  deferredNullValueError,
  discoverTools,
  givesBrowserSchemas,
  mayNameMcpTool,
  namesInSearch,
  resolveDeferredTool,
  toolCatalogNames,
  UnknownToolNamesError,
  visibleDynamicTools,
  visibleToolDefinitions,
  withCatalogTools,
  withChannelTools,
} from "../../../src/backend/agent/tool-catalog";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });
const sha = (v: unknown) => {
  const text = JSON.stringify(v);
  return { len: text.length, sha: createHash("sha256").update(text).digest("hex") };
};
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

let features: Record<string, boolean> = {};
let browser = true;
configureAdvancedFeatureGate(() => features as never);
configureBrowserGate(() => browser);
const setGate = (gate: { features: Record<string, boolean>; browser: boolean }) => {
  features = gate.features;
  browser = gate.browser;
};
const PROVIDERS = ["codex", "claude", "kimi", "antigravity", "pi", "grok", "opencode", "acp", "gemini-unknown"];
const gates: { features: Record<string, boolean>; browser: boolean }[] = [];
{
  const r = rng(7);
  gates.push({ features: Object.fromEntries(ADVANCED_FEATURE_IDS.map((f) => [f, true])), browser: true });
  gates.push({ features: Object.fromEntries(ADVANCED_FEATURE_IDS.map((f) => [f, false])), browser: false });
  gates.push({ features: { routines: false, channels: false, marketplace: false, chatApps: false, computerUse: false, remoteDesktop: true }, browser: true });
  for (let i = 0; i < 9; i++) gates.push({ features: Object.fromEntries(ADVANCED_FEATURE_IDS.map((f) => [f, r() < 0.5])), browser: r() < 0.6 });
}
const SAMPLE_NAMESPACES = [
  [],
  [{ name: "codebot", tools: [{ type: "function", name: "remember", description: "d", inputSchema: { type: "object" } }, { type: "function", name: "tool_search", description: "d", inputSchema: {} }, { type: "function", name: "custom_tool", description: "c", inputSchema: {} }] }],
  [{ name: "codebot_browser", description: "b", tools: [{ type: "function", name: "open", description: "d", inputSchema: {} }] }, { name: "other", tools: [{ type: "function", name: "x", description: "d", inputSchema: {} }] }],
  [{ name: "codebot", tools: [] }, { name: "codebot_browser", tools: [] }],
];

const gateCases: any[] = [];
const toolNames = [...new Set([...BUILTIN_TOOL_CATALOG.map((e) => e.tool), "list_routines", "channel_history", "nonexistent", "", "suggest_marketplace_app", "messaging_post"])];
for (const gate of gates) {
  setGate(gate);
  const c: any = { gate, key: advancedFeaturesKey(), hidden: toolNames.filter((n) => toolHiddenByAdvancedFeature(n)), providers: {} };
  for (const provider of PROVIDERS) {
    const defs = visibleToolDefinitions(provider as never).map((d) => ({ name: d.name, description: d.description, inputSchema: advertisedJsonSchema(z.strictObject(d.shape)) }));
    c.providers[provider] = {
      names: toolCatalogNames(provider as never),
      definitions: sha(defs),
      definitionNames: defs.map((d) => d.name),
      dynamic: sha(visibleDynamicTools(provider as never)),
      withCatalog: SAMPLE_NAMESPACES.map((ns) => sha(withCatalogTools(ns as never, provider as never))),
    };
  }
  c.withChannel = SAMPLE_NAMESPACES.map((ns) => sha(withChannelTools(ns as never)));
  c.withChannelSmall = withChannelTools(SAMPLE_NAMESPACES[1] as never).map((n) => ({ name: n.name, tools: n.tools.map((t) => t.name) }));
  gateCases.push(c);
}
// full outputs for one gate, one provider each of the three shapes
setGate(gates[0]!);
const fullOutputs = { claude: visibleDynamicTools("claude"), kimi: visibleDynamicTools("kimi"), antigravity: visibleDynamicTools("antigravity") };
const claudeBridged: any[] = [];
for (const [name, input] of [
  ["Bash", {}], ["mcp__codebot__tool_call", { name: "codebot.remember" }], ["mcp__codebot__tool_call", { tool: "codebot_browser.open" }],
  ["mcp__codebot__tool_call", { name: "mcp__codebot__remember" }], ["mcp__codebot__tool_call", { name: "nope" }], ["mcp__codebot__tool_call", null],
  ["mcp__codebot__tool_call", "str"], ["mcp__codebot__tool_call", { name: 5 }], ["mcp__codebot__tool_call", {}], ["mcp__codebot__tool_call", { name: " codebot.remember " }],
  ["mcp__codebot__tool_call", { name: "codebot_browser__snapshot" }],
] as const) claudeBridged.push({ name, input, result: claudeBridgedToolName(name, input) });

// ---- discovery and deferred calls ----
const WORDS = ["remember", "memory", "browser", "click", "workflow", "workflows", "canvas", "canvases", "send", "message", "agent", "routine", "snapshot", "type", "zzz", "web", "search", "Search", "file", "channel", "history", "take", "Ünï", "a", "the"];
const names = BUILTIN_TOOL_CATALOG.map((e) => e.name);
const params = (tool: string, args: any) => ({ threadId: "t", turnId: "u", callId: "c", namespace: "codebot", tool, arguments: args });
const discover: any[] = [];
for (let seed = 1; seed <= 260; seed++) {
  const r = rng(seed * 61);
  setGate(pick(r, gates));
  const provider = pick(r, PROVIDERS);
  let p: any;
  if (r() < 0.6) {
    const a: any = {};
    if (r() < 0.6) a.query = pick(r, [...WORDS, ...WORDS, `${pick(r, WORDS)} ${pick(r, WORDS)}`, pick(r, names), "  padded  ", r() < 0.1 ? "" : "web"]);
    if (r() < 0.5) a.queries = Array.from({ length: 1 + Math.floor(r() * 3) }, () => pick(r, [...WORDS, `${pick(r, WORDS)} ${pick(r, WORDS)}`, pick(r, names)]));
    if (r() < 0.3) a.limit = pick(r, [1, 3, 10, 3, 5, 2, 11, 0, 2.5, "3"]);
    if (r() < 0.06) a.extra = 1;
    p = params("tool_search", r() < 0.05 ? pick(r, [null, "x", [], 5]) : a);
  } else {
    const a: any = {};
    if (r() < 0.5) a.name = pick(r, [pick(r, names), "remember", "codebot.tool_search", "codebot.tool_call", "mcp__codebot__remember", "nope.x", "", "  codebot.remember  "]);
    if (r() < 0.5) a.names = Array.from({ length: 1 + Math.floor(r() * 3) }, () => pick(r, [pick(r, names), "codebot.tool_describe", "x.y", "codebot_browser.snapshot"]));
    if (r() < 0.05) a.extra = 1;
    p = params("tool_describe", r() < 0.05 ? null : a);
  }
  const gate = JSON.parse(JSON.stringify({ features, browser }));
  let result: any;
  try {
    const value = discoverTools(p as never, provider as never);
    result = { ok: { len: sha(value).len, sha: sha(value).sha, value: sha(value).len < 4000 ? value : undefined }, schemas: givesBrowserSchemas(value as never) };
  } catch (e) {
    result = { error: (e as Error).message, names: e instanceof UnknownToolNamesError ? e.names : undefined };
  }
  discover.push({ gate, provider, params: p, result, inSearch: namesInSearch(p as never, ["remember", "history read", "web", "snapshot", "workflow"]) });
}

const args = (r: () => number, entry: any) => {
  const props = Object.keys(entry.inputSchema?.properties ?? {});
  const o: any = {};
  for (const k of props) {
    if (r() < 0.5) o[k] = pick(r, ["text", "5", 5, 2.5, true, "true", null, [null], ["a", null], [], {}, { a: 1 }, "{\"a\":1}", "[1,2]", [{ x: 1 }], "  "]);
  }
  if (r() < 0.2) o.unknown = 1;
  return o;
};
const deferred: any[] = [];
for (let seed = 1; seed <= 700; seed++) {
  const r = rng(seed * 67);
  setGate(pick(r, gates));
  const provider = pick(r, PROVIDERS);
  const entry = pick(r, BUILTIN_TOOL_CATALOG);
  const callName = pick(r, [entry.name, entry.name, entry.name, ` ${entry.name} `, `mcp__${entry.namespace}__${entry.tool}`, entry.tool, `${entry.namespace}.nope`, "nope.nope", "x", "", "codebot.tool_search", "codebot.tool_describe", "codebot.tool_call", "codebot_browser.open", "open", "send", "snapshot"]);
  const inner = args(r, entry);
  const argText = pick(r, [JSON.stringify(inner), JSON.stringify(inner) + "}", JSON.stringify(inner) + '"}', '{"path":"C:\\Users\\x\\new\\file.txt"}', '{"path":"C:\\\\ok"}', '{"a":"line\nbreak"}', "not json", "", "null", " null ", '{"a":1} trailing', "[1]", '{"a":"\\u00e9 \\q"}']);
  const kind = r();
  let envelope: any;
  if (kind < 0.7) envelope = { [pick(r, ["name", "name", "tool"])]: callName, arguments: r() < 0.55 ? inner : pick(r, [argText, null, undefined, 5, [], "null"]) };
  else if (kind < 0.8) envelope = { name: callName, tool: pick(r, ["x", 5, ""]), arguments: inner };
  else if (kind < 0.9) envelope = { ...(r() < 0.6 ? { name: callName } : {}), arguments: inner, extra: 1 };
  else envelope = pick(r, [null, "text", [], 5, {}, { arguments: {} }, { name: callName }, { name: 5, arguments: 5 }, { name: "  ", arguments: {} }, { name: "a".repeat(200), arguments: {} }]);
  const p = params("tool_call", envelope);
  const gate = JSON.parse(JSON.stringify({ features, browser }));
  const note = pick(r, [null, "NOTE"]);
  const resolved = resolveDeferredTool(p as never, provider as never);
  deferred.push({
    gate, provider, params: p, note,
    argumentsError: deferredCallArgumentsError(p as never, provider as never, () => note),
    resolved,
    nullError: resolved ? deferredNullValueError(resolved, provider as never) : null,
    call: deferredCall(p as never),
  });
}
const mayName = [["codebot.tool_search"], ["codebot.tool_call", "codebot.remember"], [], ["mcp__codebot__tool_describe"], ["x"], [" codebot.tool_search "]].map((n) => ({ names: n, result: mayNameMcpTool(n) }));
setGate(gates[0]!);
const primer = browserToolsPrimer();
writeFileSync(join(out, "tool-catalog.json"), `${JSON.stringify({ gateCases, fullOutputs, claudeBridged, discover, deferred, mayName, primer })}\n`);
console.log(JSON.stringify({ gates: gateCases.length, discover: discover.length, discoverErrors: discover.filter((d) => d.result.error).length, deferred: deferred.length, resolved: deferred.filter((d) => d.resolved).length, argErr: deferred.filter((d) => d.argumentsError).length, nullErr: deferred.filter((d) => d.nullError).length }));
