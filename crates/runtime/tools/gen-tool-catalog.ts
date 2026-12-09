// biome-ignore-all lint: generator script, run by hand with bun; it reads the real tool catalog.
// Generates src/data/tool-catalog.json: the built-in tool catalog with its JSON Schemas (the output of zod through
// advertisedJsonSchema, so Rust never needs zod), the tool-to-advanced-feature map (probed through the real gate), the
// direct tools, the discovery tool schemas and the English error texts. The Velm tools (CODEBOT_VELM) are kept apart, in
// `velm`, whatever the generating shell's switch: the Rust catalog puts them back after `velm.after` while its own switch
// is on, like `velmToolDefinitions()` in src/backend/codebot-tools.ts. Run from the repo root:
//   bun crates/runtime/tools/gen-tool-catalog.ts          (write)
//   bun crates/runtime/tools/gen-tool-catalog.ts --check  (exit 1 when the file is stale)
// A vitest test (src/main/rust-bridge/runtime-catalog-data.test.ts) compares buildToolCatalogData() with the file.
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { ADVANCED_FEATURE_IDS } from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import { z } from "zod";
import { configureAdvancedFeatureGate, toolHiddenByAdvancedFeature } from "../../../src/backend/agent/advanced-feature-gate";
import { advertisedJsonSchema } from "../../../src/backend/agent/advertised-json-schema";
import { configureBrowserGate } from "../../../src/backend/agent/browser-gate";
import { CRM_TOOL_DEFINITIONS } from "../../../src/backend/agent/crm-tool";
import {
  BUILTIN_TOOL_CATALOG,
  discoverTools,
  visibleDynamicTools,
} from "../../../src/backend/agent/tool-catalog";
import { VELM_TOOL_DEFINITIONS, VELM_TOOL_NAMES } from "../../../src/backend/agent/velm-tools";
import { CHANNEL_TOOL_DEFINITIONS } from "../../../src/backend/channel-tools";
import { CODEBOT_DYNAMIC_TOOLS, CODEBOT_TOOL_DEFINITIONS } from "../../../src/backend/codebot-tools";

const here = dirname(fileURLToPath(import.meta.url));
export const DATA_PATH = join(here, "..", "src", "data", "tool-catalog.json");

const ERROR_KEYS = [
  "error.agent.toolRequestInvalid",
  "error.agent.toolCallDiscoveryTool",
  "error.agent.toolCallEnvelopeKeys",
  "error.agent.toolCallMissingName",
  "error.agent.toolCallArgumentsNotObject",
  "error.agent.toolCallUnknownTool",
] as const;

export function buildToolCatalogData() {
  const all = Object.fromEntries(ADVANCED_FEATURE_IDS.map((id) => [id, true])) as Record<string, boolean>;
  configureAdvancedFeatureGate(() => all as never);
  configureBrowserGate(() => true);
  const catalog = BUILTIN_TOOL_CATALOG.filter((entry) => !VELM_TOOL_NAMES.has(entry.tool));
  // feature map: a tool is tied to feature F when it is hidden with only F disabled
  const names = [
    ...new Set([
      ...CODEBOT_TOOL_DEFINITIONS.map((d) => d.name),
      ...catalog.map((e) => e.tool),
      ...CHANNEL_TOOL_DEFINITIONS.map((d) => d.name),
    ]),
  ].filter((name) => !VELM_TOOL_NAMES.has(name));
  const toolFeatures: Record<string, string[]> = {};
  for (const feature of ADVANCED_FEATURE_IDS) {
    configureAdvancedFeatureGate(() => ({ ...all, [feature]: false }) as never);
    for (const name of names) if (toolHiddenByAdvancedFeature(name)) (toolFeatures[name] ??= []).push(feature);
  }
  configureAdvancedFeatureGate(() => all as never);
  const claude = visibleDynamicTools("claude");
  const kimi = visibleDynamicTools("kimi");
  const DISCOVERY = ["tool_search", "tool_describe", "tool_call"];
  const codebot = claude.find((n) => n.name === "codebot")!;
  const search = codebot.tools.find((t) => t.name === "tool_search")!;
  const [searchDescription] = (search.description ?? "").split(" Catalog: ");
  const describe = codebot.tools.find((t) => t.name === "tool_describe")!;
  const call = codebot.tools.find((t) => t.name === "tool_call")!;
  const kimiCall = kimi.find((n) => n.name === "codebot")!.tools.find((t) => t.name === "tool_call")!;
  const directBrowser = claude.find((n) => n.name === "codebot_browser")!;
  const described = discoverTools({ threadId: "t", turnId: "t", callId: "c", namespace: "codebot", tool: "tool_describe", arguments: { name: "codebot.remember" } } as never, "claude") as any;
  const searched = discoverTools({ threadId: "t", turnId: "t", callId: "c", namespace: "codebot", tool: "tool_search", arguments: { query: "zzzznomatchzzzz" } } as never, "claude") as any;
  return {
    catalog,
    // The entries BUILTIN_TOOL_CATALOG has for the Velm tools while they are on (made the same way).
    velm: {
      after: CRM_TOOL_DEFINITIONS.at(-1)?.name ?? null,
      catalog: VELM_TOOL_DEFINITIONS.map((definition) => ({
        namespace: CODEBOT_DYNAMIC_TOOLS.name,
        tool: definition.name,
        name: `${CODEBOT_DYNAMIC_TOOLS.name}.${definition.name}`,
        description: definition.description,
        inputSchema: advertisedJsonSchema(z.strictObject(definition.shape)),
      })),
    },
    toolFeatures,
    directTools: codebot.tools.filter((t) => !DISCOVERY.includes(t.name)),
    codebotNamespace: { type: codebot.type, name: codebot.name, description: codebot.description },
    discovery: {
      searchDescription,
      search: search.inputSchema,
      describe: { description: describe.description, inputSchema: describe.inputSchema },
      call: { description: call.description, inputSchema: call.inputSchema },
      kimiCall: kimiCall.inputSchema,
    },
    directBrowser,
    channelTools: CHANNEL_TOOL_DEFINITIONS.map((d) => d.name),
    callNote: described.call,
    browserSearchNote: searched.note,
    texts: {
      ...Object.fromEntries(ERROR_KEYS.map((k) => [k, sourceText(k as never, {} as never)])),
      "error.agent.toolCallUnknownToolSuggest": sourceText("error.agent.toolCallUnknownToolSuggest" as never, { name: "{name}" } as never),
      "error.agent.toolCallNullValue": sourceText("error.agent.toolCallNullValue" as never, { name: "{name}", paths: "{paths}" } as never),
      "error.agent.toolDescribeUnknownNames": sourceText("error.agent.toolDescribeUnknownNames" as never, { names: "{names}" } as never),
      "error.agent.toolDescribeDiscoveryNames": sourceText("error.agent.toolDescribeDiscoveryNames" as never, { names: "{names}" } as never),
    },
  };
}

if (import.meta.main) {
  const text = `${JSON.stringify(buildToolCatalogData())}\n`;
  if (process.argv.includes("--check")) {
    let current = "";
    try {
      current = readFileSync(DATA_PATH, "utf8");
    } catch {}
    if (current !== text) {
      console.error("src/data/tool-catalog.json is stale: run bun crates/runtime/tools/gen-tool-catalog.ts");
      process.exit(1);
    }
    console.log("tool-catalog.json is current");
  } else {
    writeFileSync(DATA_PATH, text);
    console.log(`wrote ${DATA_PATH} (${text.length} bytes)`);
  }
}
