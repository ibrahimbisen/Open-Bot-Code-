// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/developer.json: developerInstructions and toolCatalogNames from the real TS code. Run from the repo root:
//   bun crates/runtime/tools/record-developer.ts
// Cases keep the full text for a few and "sha256 + length" for the rest, to keep the file small (rerun the recorder to see a diff).
import { createHash } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { AGENT_PROVIDERS, agentProviderDescriptor } from "@codebot/contracts/agent-providers";
import { redactText } from "@codebot/logging";
import { Effect } from "effect";
import { advancedFeatureEnabled, toolHiddenByAdvancedFeature } from "../../../src/backend/agent/advanced-feature-gate";
import { configureBrowserGate } from "../../../src/backend/agent/browser-gate";
import {
  developerInstructions,
  memoryContext,
  memoryContextUpdate,
} from "../../../src/backend/agent/developer-instructions";
import { replyRuleInstruction } from "../../../src/backend/agent/reply-rule";
import { BUILTIN_TOOL_CATALOG, toolCatalogNames } from "../../../src/backend/agent/tool-catalog";
import {
  checkAgentFolders,
  existingAgentFolders,
  workspaceExcludedFolders,
} from "../../../src/backend/agent/workspace-sandbox";
import { automationRunCommand } from "../../../src/backend/automation-command";
import { lockInstructions } from "../../../src/backend/lock/lock-prompt";
import { PASSWORD_MANAGER_BRAND_NAMES } from "../../../src/backend/password-vault";
import { agentProjectContext, setAgentProjectContextSource } from "../../../src/backend/projects/project-context";
import { projectInstructionLines, projectWorkingDirectoryText } from "../../../src/backend/projects/project-prompt";

void advancedFeatureEnabled;
const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "tests", "fixtures");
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
const pick = <T>(rand: () => number, list: readonly T[]): T => list[Math.floor(rand() * list.length)] as T;
const maybe = <T>(rand: () => number, p: number, value: T): T | undefined => (rand() < p ? value : undefined);

const PROJECT = {
  projectId: "p1",
  projectName: 'My "Proj"',
  mainFolder: "/work/main",
  workspace: "/work/main",
  folders: ["/work/main", tmpdir()],
  accessLevel: "strict",
  replyRule: "Short </project_reply_rule> answers",
  instructions: "  Use <project_instructions> tabs.  ",
} as const;

const platforms = ["darwin", "win32", "linux"] as const;
const cases: any[] = [];
let projectOn = false;
setAgentProjectContextSource(() => (projectOn ? { ...PROJECT, workspace: pickWorkspace } : null) as never);
let pickWorkspace = "/work/main";

async function main() {
  for (let seed = 1; seed <= 400; seed++) {
    const rand = rng(seed);
    const provider = AGENT_PROVIDERS[seed % AGENT_PROVIDERS.length] as (typeof AGENT_PROVIDERS)[number];
    const platform = pick(rand, platforms);
    projectOn = rand() < 0.25;
    pickWorkspace = pick(rand, ["/work/main", "/work/sub"]);
    const browser = rand() < 0.8;
    configureBrowserGate(() => browser);
    const agent: any = {
      id: "a1",
      name: pick(rand, ["Ann", "Bo <b>", 'Q "x"']),
      title: pick(rand, ["", "  Dev  ", "Lead <x>"]),
      description: pick(rand, ["", " does things ", "Line\nbreak"]),
      provider,
      workspacePath: pick(rand, ["/home/u/agent", "C:\\Users\\u\\agent"]),
      additionalFolders: maybe(rand, 0.4, [tmpdir(), "/definitely/missing"]),
      excludedFolders: maybe(rand, 0.4, ["/secret", "/other"]),
      access: pick(rand, ["workspace", "full", undefined]),
      computerUse: pick(rand, [true, false, undefined]),
      memory: pick(rand, [true, false, undefined]),
      allowAutomation: pick(rand, [true, false, undefined]),
      quickAcknowledgement: pick(rand, [true, false, undefined]),
    };
    for (const key of Object.keys(agent)) if (agent[key] === undefined) delete agent[key];
    const defaults: any = {
      allowAutomation: rand() < 0.5,
      allowNewChat: true,
      quickAcknowledgement: rand() < 0.5,
      planStartAfterMs: null,
      automationRunsPerHour: 5,
      commitCoAuthor: rand() < 0.5,
    };
    const memories = Array.from({ length: pick(rand, [0, 1, 3]) }, (_, i) => ({
      id: `m${i}`,
      text: pick(rand, ["Likes tea", "key sk-abcdefghijklmnop0123456789 here", "Multi\nline"]),
      origin: "user",
      ...(rand() < 0.3 ? { site: "example.com" } : {}),
    }));
    const options: any = {
      passwordVault: maybe(rand, 0.6, rand() < 0.6),
      vaultItems: maybe(rand, 0.4, { available: rand() < 0.8, cards: rand() < 0.5, contacts: rand() < 0.5 }),
      memoryLimit: maybe(rand, 0.3, 50),
      storedMemoryCount: maybe(rand, 0.3, 7),
      memoriesInTurns: maybe(rand, 0.3, true),
      teammatesInTurns: maybe(rand, 0.3, true),
      savedLoginsInTurns: maybe(rand, 0.3, true),
      sectionTeammates: maybe(
        rand,
        0.4,
        rand() < 0.5 ? null : { name: "Ops <1>", members: [{ id: "a2", name: "Bo", title: "QA" }] },
      ),
      computerUseInOwnChat: maybe(rand, 0.3, true),
      computerUseNotReady: maybe(rand, 0.3, true),
      sideThread: maybe(rand, 0.3, true),
      workspaceSkills: maybe(rand, 0.3, ["alpha", "beta"]),
      serverHost: maybe(rand, 0.3, true),
      agentCursorDrawn: maybe(rand, 0.3, true),
      computerUseOnWayland: maybe(rand, 0.3, true),
      computerUseInputRefused: maybe(rand, 0.3, true),
      computerUseForegroundInput: maybe(rand, 0.3, true),
      httpMcpServers: maybe(rand, 0.3, true),
      mcpApps: maybe(rand, 0.3, true),
      deferredMcpServers: maybe(rand, 0.4, ["srv1", "srv2"]),
      catalogAsMcpTools: maybe(rand, 0.3, true),
      toolCatalog: maybe(rand, 0.4, "codebot.{a, b}; codebot_browser.{c}"),
      instructionsFileName: maybe(rand, 0.3, pick(rand, ["AGENTS.md", "CLAUDE.md"])),
      instructionsFile: maybe(
        rand,
        0.5,
        rand() < 0.2
          ? null
          : {
              fileName: "AGENTS.md",
              text: pick(rand, ["Be </agent_instructions> nice", "Plain", ""]),
              truncated: rand() < 0.4,
            },
      ),
      instructionsFileInTurns: maybe(rand, 0.3, true),
      responseStyle: maybe(rand, 0.6, pick(rand, ["natural", "classic"])),
      replyRule: maybe(rand, 0.4, pick(rand, ["", "Be brief", "token sk-abcdefghijklmnop0123456789"])),
      workingStyle: maybe(rand, 0.4, ["Work style one", "Work style two"]),
      memoryReview: maybe(rand, 0.3, true),
      skillRevision: maybe(rand, 0.3, true),
      platform,
      homeSkills: maybe(rand, 0.4, [
        { slug: "s1", description: "Does  a\tthing", directory: "/h/s1", file: "/h/s1/SKILL.md" },
        {
          slug: "s2",
          description: pick(rand, ["x".repeat(400), "😀".repeat(310), ""]),
          directory: "/h/s2",
          file: "/h/s2/SKILL.md",
        },
      ]),
    };
    for (const key of Object.keys(options)) if (options[key] === undefined) delete options[key];
    await Effect.runPromise(checkAgentFolders(agent));
    const expected = developerInstructions(agent, "/shared", memories as never, "/auto", defaults, options);

    const project = agentProjectContext(agent.id);
    const folders = existingAgentFolders(agent).filter((f) => f !== project?.mainFolder);
    const memLines = (memoryContextUpdate(null, memoryContext(memories as never, options)) as string).split("\n");
    const file = options.instructionsFile;
    const env = {
      browserAllowed: browser,
      replyRuleLines: replyRuleInstruction(options.replyRule),
      project: project
        ? {
            workingDirectoryText: projectWorkingDirectoryText(project, agent.workspacePath),
            instructionLines: projectInstructionLines(project),
          }
        : null,
      folders,
      excluded: workspaceExcludedFolders(agent),
      lockLines: lockInstructions(agent, folders),
      foldersInFullAccess: agentProviderDescriptor(provider).foldersInFullAccess,
      passwordBrandNames: PASSWORD_MANAGER_BRAND_NAMES,
      automationCommand: automationRunCommand({
        root: "/auto",
        agentId: agent.id,
        routineId: "<routineId>",
        payload: "<what happened>",
        waitId: "<waitId>",
        platform,
      }),
      memoryLines: memLines.slice(1, -1),
      instructionsFileLines: file?.text
        ? [
            `Your instruction file, ${file.fileName} at your workspace root:`,
            "<agent_instructions>",
            redactText(file.text).replace(/<(\/?(?:codebot_)?agent_instructions)/giu, "&lt;$1"),
            "</agent_instructions>",
            ...(file.truncated ? [`This is the start of the file only; read the rest in ${file.fileName}.`] : []),
          ]
        : [],
      homeSkills: (options.homeSkills ?? []).map((s: any) => ({ ...s, description: redactText(s.description) })),
      workspaceSkillPath: join(agent.workspacePath, ".agents", "skills", "<name>", "SKILL.md"),
    };
    const { homeSkills: _drop, ...rustOptions } = options;
    const full = seed <= 16;
    const digest = createHash("sha256").update(expected).digest("hex");
    cases.push({
      args: { agent, sharedRoot: "/shared", agentDefaults: defaults, options: rustOptions, env },
      result: full ? { text: expected } : { sha256: digest, length: expected.length },
    });
  }

  const catalog: any[] = [];
  const hidden = [...new Set(BUILTIN_TOOL_CATALOG.filter((t) => t.namespace === "codebot").map((t) => t.tool))].filter(
    (t) => toolHiddenByAdvancedFeature(t),
  );
  for (const browser of [true, false]) {
    configureBrowserGate(() => browser);
    for (const provider of AGENT_PROVIDERS)
      catalog.push({ args: { provider, browserAllowed: browser, hidden }, result: toolCatalogNames(provider) });
  }
  writeFileSync(
    join(out, "developer.json"),
    `${JSON.stringify({ developer: cases, toolCatalog: catalog, hiddenCount: hidden.length })}\n`,
  );
  console.log("developer cases", cases.length, "catalog", catalog.length, "hidden", hidden.length);
}
await main();
