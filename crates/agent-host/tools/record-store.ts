// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Agent store recorder (AGENT-STORE). Records tests/fixtures/store-scenarios.json from the REAL AgentStore on a REAL
// CodeBotDatabase in a temporary folder (no Electron). Each scenario starts from an empty folder; its steps are data
// (the Rust replay in tests/store.rs runs the same steps on the Rust store). After each step the file keeps:
//   result | error {message, reference}   the value or the error the app channel would see (runCauseEffect)
//   events, receipts                      the new rows of orchestration_events / orchestration_command_receipts
//   agents, threads, sessions, files      the rows of projection_agents (agent_json as stored text), projection_threads,
//                                         projection_provider_sessions, and every path under the folder, when changed
// Values are normalized the same way on both sides: the folder is `<root>`, each UUID is `<uuid:n>` (n in the order of
// first appearance), each ISO time is `<time>`. Lists without an order (threads, sessions, files) are sorted after that.
// Arguments may hold `${name}` (an id saved by `save`), `${legacy:name}` (its `bot-` spelling) and `${root}`.
// Run from the repo root:  bun crates/agent-host/tools/record-store.ts
import {
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";

const { AgentStore } = await import("../../../src/backend/agent-store");
const { CodeBotDatabase } = await import("../../../src/backend/codebot-database");
const { runCauseEffect } = await import("../../../src/backend/effect-boundary");
const { errorReference } = await import("../../../packages/user-errors/src/reference");
const { legacyAgentId } = await import("../../../packages/contracts/src/validation");

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
const PNG2 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
const OP1 = "11111111-1111-4111-8111-111111111111";
const OP2 = "22222222-2222-4222-8222-222222222222";
const OP3 = "33333333-3333-4333-8333-333333333333";
const OP4 = "44444444-4444-4444-8444-444444444444";
const UNKNOWN = "agent-00000000-0000-4000-8000-000000000000";
const HIDDEN_AT = "2026-01-02T03:04:05.006Z";
const LAYOUT = {
  revision: 3,
  sections: [{ id: "team", name: "Team" }],
  order: ["people", "team", "unassigned"],
  agentAssignments: {},
  agentOrder: [],
};
const DRAFT = {
  name: "  Grace  ",
  title: " Admiral ",
  description: " Writes compilers. ",
  avatarSeed: "grace-1",
  avatarHue: 215,
  sectionId: null,
};
const MARKET = { listingId: "listing-1", versionId: "version-1", version: 2, skillIds: ["skill-a"], routineIds: [] };
const OVERRIDES = { "codex:default": { sandbox: "workspace-write", search: true } };
const create = (name: string, more: Record<string, unknown> = {}) => ({
  name,
  description: "",
  avatarSeed: "seed-1",
  avatarHue: null,
  ...more,
});
const legacyV1 = (id: string, more: Record<string, unknown> = {}) => ({
  id,
  name: "Legacy",
  title: "Old",
  description: "From bots.json",
  notifications: true,
  model: "claude-sonnet-4",
  reasoningEffort: "medium",
  threadId: "external-thread-1",
  workspacePath: "${root}/home/CodeBot/Bots/" + id,
  preview: "Hi",
  updatedAt: "2025-05-05T05:05:05.555Z",
  avatarShape: "blob",
  avatarColor: "blue",
  ...more,
});
const storedV2 = (id: string, more: Record<string, unknown> = {}) => ({
  id,
  name: "Stored",
  title: "",
  description: "",
  notifications: false,
  model: "grok-4",
  reasoningEffort: "low",
  threadId: null,
  workspacePath: "${root}/home/CodeBot/Agents/" + id,
  preview: "",
  updatedAt: null,
  avatarSeed: "s",
  avatarHue: 55,
  avatarUrl: "https://x/y.png",
  futureField: { kept: [1, 2.5] },
  ...more,
});

type Step = { op: string; args?: unknown[]; save?: string };
const scenarios: Array<{ name: string; steps: Step[] }> = [
  {
    name: "lifecycle",
    steps: [
      { op: "start" },
      { op: "list" },
      {
        op: "create",
        args: [create("  Ada  ", { description: " helper ", avatarSeed: "ada-1", avatarHue: 30 })],
        save: "a1",
      },
      { op: "create", args: [create("Bob", { avatarColor: "#3366ff" })], save: "a2" },
      { op: "create", args: [create("   ")] },
      { op: "create", args: [create("x".repeat(81))] },
      { op: "create", args: [create("Long", { description: "d".repeat(2001) })] },
      { op: "create", args: [create("Seed", { avatarSeed: "Bad Seed" })] },
      { op: "create", args: [create("Hue", { avatarHue: 31 })] },
      { op: "create", args: [create("Color", { avatarColor: "red" })] },
      { op: "create", args: [create("Gray", { avatarHue: 100, avatarColor: "#808080" })], save: "a3" },
      { op: "list" },
      { op: "get", args: ["${a1}"] },
      {
        op: "update",
        args: [
          {
            agentId: "${a1}",
            name: "Ada Lovelace",
            title: " Engineer ",
            provider: "claude",
            model: "claude-opus-5-5",
            reasoningEffort: "high",
            fastMode: true,
            ultrafast: true,
          },
        ],
      },
      { op: "update", args: [{ agentId: "${a1}", model: "claude-haiku-5-5" }, "${a2}"] },
      { op: "update", args: [{ agentId: "${a1}", reasoningEffort: "max" }, "${a2}"] },
      { op: "update", args: [{ agentId: "${a1}", provider: "codex" }] },
      { op: "update", args: [{ agentId: "${a1}", provider: "nope" }] },
      { op: "update", args: [{ agentId: "${a1}", model: "-bad" }] },
      { op: "update", args: [{ agentId: "${a1}", reasoningEffort: "huge" }] },
      { op: "update", args: [{ agentId: "${a1}", access: "root" }] },
      { op: "update", args: [{ agentId: "${a1}", additionalFolders: [""] }] },
      { op: "update", args: [{ agentId: "${a1}", ultrafast: true }] },
      { op: "update", args: [{ agentId: "${a1}", taskLimit: 9 }] },
      { op: "update", args: [{ agentId: "${a1}", backupModels: { automatic: "yes", order: [] } }] },
      { op: "update", args: [{ agentId: "${a1}", name: "" }] },
      { op: "update", args: [{ agentId: UNKNOWN, name: "Nobody" }] },
      {
        op: "update",
        args: [
          {
            agentId: "${a1}",
            allowAutomation: false,
            allowNewChat: true,
            quickAcknowledgement: true,
            memory: false,
            busyMessageMode: "steer",
            taskLimit: 2,
            backupModels: { automatic: true, order: [{ provider: "claude", model: "claude-haiku-5-5" }] },
            additionalFolders: ["/tmp/extra"],
            excludedFolders: ["${root}/home/CodeBot/Agents/${a1}/secret"],
            computerUse: false,
            browserProfileId: "0123456789abcdef0123456789abcdef",
            providerAccountId: "work",
            pinnedAccountId: "work",
            usageLimitReturn: { provider: "codex", model: "gpt-6-luna", reasoningEffort: "low" },
            pendingRuntime: { provider: "claude", model: "claude-opus-5-5", reasoningEffort: "high" },
            chatColor: "#00ff00",
            notifications: false,
          },
        ],
      },
      {
        op: "update",
        args: [
          {
            agentId: "${a1}",
            allowAutomation: null,
            allowNewChat: null,
            quickAcknowledgement: null,
            memory: true,
            busyMessageMode: null,
            taskLimit: null,
            backupModels: null,
            additionalFolders: [],
            excludedFolders: [],
            chatColor: null,
            usageLimitReturn: null,
            pendingRuntime: null,
            pinnedAccountId: null,
          },
        ],
      },
      { op: "update", args: [{ agentId: "${a1}", providerAccountId: "default", ownBrowserSession: false }] },
      { op: "update", args: [{ agentId: "${a2}", avatarHue: 245 }] },
      { op: "update", args: [{ agentId: "${a2}", avatarColor: "#ff0000" }] },
      { op: "update", args: [{ agentId: "${a2}", avatarColor: null }] },
      { op: "update", args: [{ agentId: "${a2}", avatarSeed: "new-seed", avatarHue: null }] },
      { op: "setHidden", args: ["${a2}", HIDDEN_AT] },
      { op: "setHidden", args: ["${a2}", HIDDEN_AT] },
      { op: "isHidden", args: ["${a2}"] },
      { op: "setHidden", args: ["${a3}", "yesterday"] },
      { op: "setHidden", args: ["${a2}", null] },
      { op: "setMarketplaceSource", args: ["${a1}", MARKET] },
      { op: "setSessionSettingOverrides", args: ["${a1}", OVERRIDES, "codex:default"] },
      { op: "setSessionSettingOverrides", args: ["${a1}", OVERRIDES, "claude:default"] },
      { op: "setSessionSettingOverrides", args: ["${a1}", { "": {} }] },
      { op: "clearSessionSettingReset", args: ["${a1}", "codex:default"] },
      { op: "clearSessionSettingReset", args: ["${a1}", "missing"] },
      { op: "setAvatar", args: ["${a1}", { mimeType: "image/png", base64: PNG }] },
      { op: "resolveAvatar", args: ["${a1}"] },
      { op: "setAvatar", args: ["${a1}", { mimeType: "image/png", base64: PNG2 }] },
      { op: "setAvatar", args: ["${a1}", { mimeType: "image/jpeg", base64: PNG }] },
      { op: "setAvatar", args: ["${a1}", null] },
      { op: "resolveAvatar", args: ["${a1}"] },
      { op: "ensureThreadId", args: ["${a1}"] },
      { op: "ensureThreadId", args: ["${a1}"] },
      { op: "ownsThread", args: ["codebot-thread-${a1}"] },
      { op: "mainThreadAgentId", args: ["codebot-thread-${a1}"] },
      { op: "updatePreview", args: ["${a1}", "p".repeat(179) + "😀tail"] },
      { op: "clearPreview", args: ["${a1}"] },
      { op: "bindProviderSession", args: ["${a1}", "codex", "external-1"] },
      { op: "activeProviderSession", args: ["${a1}"] },
      { op: "bindProviderSession", args: ["${a2}", "codex", "external-2"] },
      { op: "providerOf", args: ["${a1}"] },
      { op: "getOrCreate", args: ["helper-bot"] },
      { op: "getOrCreate", args: ["helper-bot", "Other"] },
      { op: "getOrCreate", args: ["named-bot", "Named", "Title"] },
      { op: "getOrCreate", args: ["Bad Id"] },
      { op: "existing", args: [UNKNOWN] },
      { op: "existing", args: ["${a3}"] },
      { op: "delete", args: ["${a2}"] },
      { op: "delete", args: [UNKNOWN] },
      { op: "delete", args: ["Bad Id"] },
      { op: "start" },
      { op: "list" },
    ],
  },
  {
    name: "duplicate",
    steps: [
      { op: "start" },
      { op: "create", args: [create("Ada", { avatarHue: 30, avatarColor: "#3366ff" })], save: "a1" },
      { op: "mkdir", args: ["home/CodeBot/Agents/${a1}/sub"] },
      { op: "writeFile", args: ["home/CodeBot/Agents/${a1}/sub/f.txt", "inside"] },
      { op: "writeFile", args: ["home/CodeBot/Agents/${a1}/top.txt", "top"] },
      { op: "symlink", args: ["sub/f.txt", "home/CodeBot/Agents/${a1}/relative-link"] },
      { op: "symlink", args: ["${root}/home/CodeBot/Agents/${a1}/sub", "home/CodeBot/Agents/${a1}/absolute-link"] },
      { op: "symlink", args: ["/etc/hosts", "home/CodeBot/Agents/${a1}/outside-link"] },
      {
        op: "update",
        args: [
          {
            agentId: "${a1}",
            excludedFolders: ["${root}/home/CodeBot/Agents/${a1}/sub", "/elsewhere"],
            busyMessageMode: "queue",
            taskLimit: 3,
            memory: false,
          },
        ],
      },
      { op: "setAvatar", args: ["${a1}", { mimeType: "image/png", base64: PNG }] },
      { op: "duplicate", args: ["${a1}", OP1], save: "d1" },
      { op: "committedDuplication", args: [OP1, "${a1}"] },
      { op: "commitDuplication", args: ["${d1}", OP1, "${a1}", LAYOUT] },
      { op: "committedDuplication", args: [OP1, "${a1}"] },
      { op: "commitDuplication", args: ["${d1}", OP1, "${a1}", LAYOUT] },
      { op: "duplicate", args: ["${a1}", OP1] },
      { op: "duplicate", args: ["${a1}", "not-a-uuid"] },
      { op: "duplicate", args: [UNKNOWN, OP3] },
      { op: "duplicate", args: ["${a1}", OP2], save: "d2" },
      { op: "duplicate", args: ["${d1}", OP4], save: "d3" },
      { op: "committedDuplication", args: ["bad", "${a1}"] },
      { op: "start" },
      { op: "list" },
      { op: "delete", args: ["${d1}"] },
      { op: "committedDuplication", args: [OP1, "${a1}"] },
    ],
  },
  {
    name: "profile",
    steps: [
      { op: "start" },
      { op: "create", args: [create("Draft"), OP3], save: "a1" },
      { op: "saveReviewedProfile", args: ["${a1}", { ...DRAFT, name: " " }] },
      { op: "saveReviewedProfile", args: ["${a1}", DRAFT] },
      {
        op: "commitReviewedProfile",
        args: ["${a1}", { ...DRAFT, avatarHue: null, name: "Grace H" }, "agent-profile:" + OP3, LAYOUT],
      },
      { op: "commitReviewedProfile", args: ["${a1}", { ...DRAFT, name: "Ignored" }, "agent-profile:" + OP3, LAYOUT] },
      { op: "create", args: [create("Abandoned"), OP4], save: "a2" },
      { op: "create", args: [create("Bad op"), "not-a-uuid"] },
      { op: "start" },
      { op: "list" },
    ],
  },
  {
    name: "legacy-v1",
    steps: [
      {
        op: "writeFile",
        args: [
          "userData/bots.json",
          JSON.stringify({
            version: 1,
            examplesInitialized: false,
            bots: [legacyV1("bot-legacy-one"), legacyV1("plain-two", { threadId: null, model: "gpt-5" })],
          }),
        ],
      },
      { op: "mkdir", args: ["home/CodeBot/Bots/bot-legacy-one"] },
      { op: "writeFile", args: ["home/CodeBot/Bots/bot-legacy-one/notes.md", "kept"] },
      { op: "start" },
      { op: "list" },
      { op: "start" },
    ],
  },
  {
    name: "legacy-v2",
    steps: [
      {
        op: "writeFile",
        args: [
          "userData/bots.json",
          "﻿" +
            JSON.stringify({
              version: 2,
              examplesInitialized: true,
              bots: [
                storedV2("stored-one"),
                storedV2("stored-two", {
                  provider: "claude",
                  model: "claude-x",
                  threadId: "t-2",
                  marketplaceSource: { ...MARKET, version: 1 },
                }),
              ],
            }),
        ],
      },
      { op: "start" },
      { op: "list" },
    ],
  },
  {
    name: "legacy-corrupt-json",
    steps: [{ op: "writeFile", args: ["userData/bots.json", "{not json"] }, { op: "start" }],
  },
  {
    name: "legacy-empty",
    steps: [{ op: "writeFile", args: ["userData/bots.json", " \n\u0000 "] }, { op: "start" }, { op: "list" }],
  },
  {
    name: "legacy-role",
    steps: [
      {
        op: "writeFile",
        args: [
          "userData/bots.json",
          JSON.stringify({ version: 2, examplesInitialized: true, bots: [{ ...storedV2("x1"), role: "dev" }] }),
        ],
      },
      { op: "start" },
    ],
  },
  {
    name: "legacy-duplicate-ids",
    steps: [
      {
        op: "writeFile",
        args: [
          "userData/bots.json",
          JSON.stringify({ version: 2, examplesInitialized: true, bots: [storedV2("x1"), storedV2("x1")] }),
        ],
      },
      { op: "start" },
    ],
  },
  {
    name: "legacy-version-3",
    steps: [
      {
        op: "writeFile",
        args: ["userData/bots.json", JSON.stringify({ version: 3, examplesInitialized: true, bots: [] })],
      },
      { op: "start" },
    ],
  },
  {
    name: "legacy-not-boolean",
    steps: [
      {
        op: "writeFile",
        args: ["userData/bots.json", JSON.stringify({ version: 2, examplesInitialized: 1, bots: [] })],
      },
      { op: "start" },
    ],
  },
  {
    name: "legacy-bad-agent",
    steps: [
      {
        op: "writeFile",
        args: [
          "userData/bots.json",
          JSON.stringify({ version: 2, examplesInitialized: true, bots: [storedV2("x1", { avatarSeed: "Bad" })] }),
        ],
      },
      { op: "start" },
    ],
  },
  {
    name: "repairs",
    steps: [
      { op: "start" },
      { op: "create", args: [create("Fix me")], save: "a1" },
      { op: "create", args: [create("Fine")], save: "a2" },
      {
        op: "sql",
        args: [
          "UPDATE projection_agents SET agent_json = json_set(agent_json, '$.model', 5, '$.hiddenAt', 'soon', '$.name', 7, '$.additionalFolders', json_array('/ok', '', 3), '$.provider', 'nope', '$.avatarHue', 31, '$.marketplaceSource', 'x', '$.reasoningEffort', 'loud') WHERE agent_id = '${a1}'",
        ],
      },
      { op: "start" },
      { op: "list" },
      { op: "start" },
    ],
  },
  {
    name: "unreadable",
    steps: [
      { op: "start" },
      { op: "create", args: [create("Broken")], save: "a1" },
      {
        op: "sql",
        args: [
          "UPDATE projection_agents SET agent_json = json_remove(agent_json, '$.workspacePath') WHERE agent_id = '${a1}'",
        ],
      },
      { op: "start" },
    ],
  },
  {
    name: "roster-restore",
    steps: [
      { op: "start" },
      { op: "create", args: [create("Kept")], save: "a1" },
      { op: "create", args: [create("Lost")], save: "a2" },
      { op: "sql", args: ["DELETE FROM projection_agents WHERE agent_id = '${a2}'"] },
      { op: "start" },
      { op: "list" },
    ],
  },
  {
    name: "fast-mode-reset",
    steps: [
      { op: "start" },
      { op: "create", args: [create("Fast")], save: "a1" },
      { op: "create", args: [create("Codex")], save: "a2" },
      { op: "update", args: [{ agentId: "${a1}", provider: "claude", model: "claude-opus-5-5", fastMode: true }] },
      { op: "update", args: [{ agentId: "${a2}", fastMode: true }] },
      {
        op: "sql",
        args: ["DELETE FROM orchestration_command_receipts WHERE command_id = 'agent-fast-mode:claude-reset:v1'"],
      },
      { op: "start" },
      { op: "list" },
    ],
  },
  {
    name: "legacy-folders",
    steps: [
      { op: "start" },
      { op: "create", args: [create("Moved")], save: "a1" },
      { op: "create", args: [create("Foreign")], save: "a2" },
      { op: "create", args: [create("Avatar")], save: "a3" },
      { op: "setAvatar", args: ["${a3}", { mimeType: "image/png", base64: PNG }] },
      { op: "rename", args: ["home/CodeBot/Agents/${a1}", "home/CodeBot/Bots/${legacy:a1}"] },
      { op: "rmdir", args: ["home/CodeBot/Agents/${a2}"] },
      {
        op: "sql",
        args: [
          "UPDATE projection_agents SET agent_json = json_set(agent_json, '$.workspacePath', '/Users/someone-else/CodeBot/Agents/${a2}', '$.excludedFolders', json_array('/Users/someone-else/CodeBot/Agents/${a2}/x', '/opt/other')) WHERE agent_id = '${a2}'",
        ],
      },
      { op: "rename", args: ["userData/avatars/agents/${a3}", "userData/avatars/agents/${legacy:a3}"] },
      { op: "mkdir", args: ["home/CodeBot/Bots/old.codebot-stage/inner"] },
      { op: "start" },
      { op: "list" },
    ],
  },
  {
    name: "unclaimed-thread",
    steps: [
      { op: "start" },
      { op: "create", args: [create("Threaded")], save: "a1" },
      { op: "ensureThreadId", args: ["${a1}"] },
      { op: "restoreThreadIdentity", args: ["${a1}", null, null] },
      { op: "updatePreview", args: ["${a1}", "forgotten"] },
      { op: "start" },
      { op: "list" },
    ],
  },
  {
    name: "pending-duplication-markers",
    steps: [
      { op: "start" },
      { op: "create", args: [create("Source")], save: "a1" },
      {
        op: "writeFile",
        args: [
          "userData/agent-duplications/agent-55555555-5555-4555-8555-555555555555.pending",
          JSON.stringify({ operationId: OP2, sourceBotId: "${a1}" }),
        ],
      },
      { op: "mkdir", args: ["home/CodeBot/Agents/agent-55555555-5555-4555-8555-555555555555.codebot-stage"] },
      { op: "writeFile", args: ["userData/agent-duplications/not-an-agent.pending", "{}"] },
      {
        op: "writeFile",
        args: ["userData/agent-profile-creations/agent-66666666-6666-4666-8666-666666666666." + OP1 + ".pending", ""],
      },
      { op: "mkdir", args: ["home/CodeBot/Agents/agent-66666666-6666-4666-8666-666666666666"] },
      { op: "start" },
      { op: "list" },
    ],
  },
  {
    name: "persist-failure",
    steps: [
      { op: "start" },
      { op: "create", args: [create("Before")], save: "a1" },
      {
        op: "sql",
        args: [
          "CREATE TRIGGER block_agents BEFORE UPDATE ON projection_agents BEGIN SELECT RAISE(ABORT, 'blocked by test'); END",
        ],
      },
      { op: "update", args: [{ agentId: "${a1}", name: "After", busyMessageMode: "queue" }] },
      { op: "setHidden", args: ["${a1}", HIDDEN_AT] },
      { op: "setAvatar", args: ["${a1}", { mimeType: "image/png", base64: PNG }] },
      { op: "setSessionSettingOverrides", args: ["${a1}", OVERRIDES, "codex:default"] },
      { op: "saveReviewedProfile", args: ["${a1}", DRAFT] },
      { op: "get", args: ["${a1}"] },
      { op: "sql", args: ["DROP TRIGGER block_agents"] },
      {
        op: "sql",
        args: [
          "CREATE TRIGGER block_insert BEFORE INSERT ON projection_agents BEGIN SELECT RAISE(ABORT, 'no inserts'); END",
        ],
      },
      { op: "create", args: [create("Never")] },
      { op: "list" },
    ],
  },
  {
    name: "host-limit",
    steps: [
      { op: "start" },
      { op: "createMany", args: [100] },
      { op: "create", args: [create("One too many")] },
      { op: "getOrCreate", args: ["late-bot"] },
      { op: "duplicate", args: ["${first}", OP1] },
    ],
  },
];

// ---------- the runner ----------

// A UUID, also in the spaced form of a name made from an id ("Agent 298e609d F96c 46c1 9dad Ae0f89e19057").
const UUID = /[0-9a-f]{8}[- ][0-9a-f]{4}[- ][0-9a-f]{4}[- ][0-9a-f]{4}[- ][0-9a-f]{12}/gi;
const TIME = /\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z/g;

function normalizer(root: string) {
  const ids = new Map<string, number>();
  const text = (value: string) =>
    value
      .split(root)
      .join("<root>")
      .replace(UUID, (id) => {
        const key = id.toLowerCase().replaceAll(" ", "-");
        if (!ids.has(key)) ids.set(key, ids.size + 1);
        return `<uuid:${ids.get(key)}>`;
      })
      .replace(TIME, "<time>");
  const norm = (value: unknown): unknown => {
    if (typeof value === "string") return text(value);
    if (Array.isArray(value)) return value.map(norm);
    if (value && typeof value === "object")
      return Object.fromEntries(Object.entries(value).map(([key, item]) => [text(key), norm(item)]));
    return value;
  };
  return norm;
}

function listFiles(root: string): string[] {
  const found: string[] = [];
  const walk = (folder: string, prefix: string) => {
    for (const name of readdirSync(folder)) {
      const path = join(folder, name);
      const relative = prefix ? `${prefix}/${name}` : name;
      if (relative.startsWith("userData/codebot.db")) continue;
      const stats = lstatSync(path);
      const mode = (stats.mode & 0o777).toString(8);
      if (stats.isSymbolicLink()) found.push(`${relative} -> ${readlinkSync(path)}`);
      else if (stats.isDirectory()) {
        found.push(`${relative}/ ${mode}`);
        walk(path, relative);
      } else {
        // The text is measured with the folder as `<root>`, so the size does not depend on the temporary folder.
        const bytes = readFileSync(path);
        const text = bytes.includes(0) ? null : bytes.toString("utf8").split(root).join("<root>");
        const size = text === null ? bytes.length : Buffer.byteLength(text);
        const shown = text !== null && size <= 400 ? JSON.stringify(text) : `${size} bytes`;
        found.push(`${relative} ${mode} ${shown}`);
      }
    }
  };
  walk(root, "");
  return found;
}

function dbState(db: any) {
  const connection = db.connection ?? db.core?.connection;
  return connection;
}

async function runScenario(scenario: { name: string; steps: Step[] }) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "agent-store-")));
  const userData = join(root, "userData");
  const home = join(root, "home");
  mkdirSync(userData, { recursive: true });
  mkdirSync(home, { recursive: true });
  const norm = normalizer(root);
  const saved = new Map<string, string>();
  const fill = (value: unknown): any => {
    if (typeof value === "string")
      return value
        .replace(/\$\{root\}/g, root)
        .replace(/\$\{legacy:([a-z0-9]+)\}/g, (_, name) => legacyAgentId(saved.get(name) ?? name))
        .replace(/\$\{([a-z0-9]+)\}/g, (_, name) => saved.get(name) ?? `\${${name}}`);
    if (Array.isArray(value)) return value.map(fill);
    if (value && typeof value === "object")
      return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, fill(item)]));
    return value;
  };
  let db: any = null;
  let store: any = null;
  let lastSequence = 0;
  const seenReceipts = new Set<string>();
  let previous: Record<string, string> = {};
  const steps: any[] = [];
  for (const step of scenario.steps) {
    const args = fill(step.args ?? []);
    const entry: any = { op: step.op };
    if (step.args) entry.args = step.args;
    if (step.save) entry.save = step.save;
    let result: unknown;
    let failed: unknown;
    try {
      result = await runOp(step.op, args);
    } catch (error) {
      failed = error;
    }
    if (failed !== undefined) {
      const message = failed instanceof Error ? failed.message : String(failed);
      entry.error = norm({ message, reference: errorReference(failed) });
    } else {
      entry.result = norm(result === undefined ? null : result);
      if (step.save && result && typeof result === "object") saved.set(step.save, (result as any).id);
    }
    if (db) {
      const connection = dbState(db);
      const events = connection
        .prepare(
          "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, payload_json FROM orchestration_events WHERE sequence > ? ORDER BY sequence",
        )
        .all(lastSequence) as any[];
      if (events.length > 0) lastSequence = Number(events[events.length - 1].sequence);
      entry.events = norm(
        events.map((row) => [
          row.command_id,
          row.aggregate_type,
          row.aggregate_id,
          row.event_type,
          JSON.parse(row.payload_json),
        ]),
      );
      const receipts = (
        connection
          .prepare(
            "SELECT command_id, result_json FROM orchestration_command_receipts ORDER BY first_sequence, command_id",
          )
          .all() as any[]
      ).filter((row) => !seenReceipts.has(row.command_id));
      for (const row of receipts) seenReceipts.add(row.command_id);
      entry.receipts = norm(receipts.map((row) => [row.command_id, JSON.parse(row.result_json)]));
      const snapshot: Record<string, unknown> = {
        agents: (
          connection
            .prepare(
              "SELECT agent_id, thread_id, model, updated_at, sort_order, agent_json FROM projection_agents ORDER BY sort_order, agent_id",
            )
            .all() as any[]
        ).map((row) => [
          row.agent_id,
          row.thread_id,
          row.model,
          row.updated_at,
          Number(row.sort_order),
          row.agent_json,
        ]),
        threads: (
          connection.prepare("SELECT thread_id, agent_id, title, active_turn_id FROM projection_threads").all() as any[]
        ).map((row) => [row.thread_id, row.agent_id, row.title, row.active_turn_id]),
        sessions: (
          connection
            .prepare(
              "SELECT thread_id, provider, external_session_id, model, effort, state, resume_cursor FROM projection_provider_sessions",
            )
            .all() as any[]
        ).map((row) => [
          row.thread_id,
          row.provider,
          row.external_session_id,
          row.model,
          row.effort,
          row.state,
          row.resume_cursor,
        ]),
        files: listFiles(root),
      };
      for (const [key, value] of Object.entries(snapshot)) {
        const raw = JSON.stringify(value);
        if (previous[key] === raw) continue;
        previous[key] = raw;
        const normalized = norm(value) as unknown[];
        entry[key] =
          key === "agents"
            ? normalized
            : [...normalized].sort((left, right) =>
                JSON.stringify(left) < JSON.stringify(right)
                  ? -1
                  : JSON.stringify(left) > JSON.stringify(right)
                    ? 1
                    : 0,
              );
      }
    }
    steps.push(entry);
  }
  db?.close();
  rmSync(root, { recursive: true, force: true });
  return { name: scenario.name, steps };

  async function runOp(op: string, args: any[]): Promise<unknown> {
    const path = (relative: string) => join(root, relative);
    switch (op) {
      case "start":
        db?.close();
        db = new CodeBotDatabase(userData);
        store = new AgentStore(userData, home, db);
        await runCauseEffect(store.initialize());
        return null;
      case "writeFile":
        mkdirSync(dirname(path(args[0])), { recursive: true });
        writeFileSync(path(args[0]), args[1]);
        return null;
      case "mkdir":
        mkdirSync(path(args[0]), { recursive: true });
        return null;
      case "rmdir":
        rmSync(path(args[0]), { recursive: true, force: true });
        return null;
      case "rename":
        mkdirSync(dirname(path(args[1])), { recursive: true });
        (await import("node:fs")).renameSync(path(args[0]), path(args[1]));
        return null;
      case "symlink":
        symlinkSync(args[0], path(args[1]));
        return null;
      case "sql":
        dbState(db).exec(args[0]);
        return null;
      case "createMany": {
        let first: string | undefined;
        for (let index = 0; index < args[0]; index += 1) {
          const agent = await runCauseEffect(store.createAgent(create(`Agent ${index}`)));
          first ??= agent.id;
        }
        saved.set("first", first as string);
        return store.list().length;
      }
      case "list":
        return store.list();
      case "get":
        return store.get(args[0]) ?? null;
      case "isHidden":
        return store.isHidden(args[0]);
      case "providerOf":
        return store.providerOf(args[0]) ?? null;
      case "ownsThread":
        return store.ownsThread(args[0]);
      case "mainThreadAgentId":
        return store.mainThreadAgentId(args[0]);
      case "create":
        return await runCauseEffect(store.createAgent(args[0], args[1]));
      case "update":
        return await runCauseEffect(store.updateAgent(args[0], args[1]));
      case "setHidden":
        return store.setHidden(args[0], args[1]);
      case "setMarketplaceSource":
        return store.setMarketplaceSource(args[0], args[1]);
      case "setSessionSettingOverrides":
        return store.setSessionSettingOverrides(args[0], args[1], args[2]);
      case "clearSessionSettingReset":
        return store.clearSessionSettingReset(args[0], args[1]) ?? null;
      case "setAvatar":
        return await runCauseEffect(
          store.setAvatar(
            args[0],
            args[1] === null
              ? null
              : { mimeType: args[1].mimeType, bytes: new Uint8Array(Buffer.from(args[1].base64, "base64")) },
          ),
        );
      case "resolveAvatar":
        return store.resolveAvatar(args[0]);
      case "delete":
        return await runCauseEffect(store.deleteAgent(args[0]));
      case "existing":
        return await runCauseEffect(store.existing(args[0]));
      case "getOrCreate":
        return await runCauseEffect(store.getOrCreate(args[0], args[1], args[2]));
      case "ensureThreadId":
        return await runCauseEffect(store.ensureThreadId(args[0]));
      case "restoreThreadIdentity":
        return store.restoreThreadIdentity(args[0], args[1], args[2]) ?? null;
      case "updatePreview":
        return (await runCauseEffect(store.updatePreview(args[0], args[1]))) ?? null;
      case "clearPreview":
        return (await runCauseEffect(store.clearPreview(args[0]))) ?? null;
      case "bindProviderSession":
        return store.bindProviderSession(args[0], args[1], args[2]);
      case "activeProviderSession":
        return store.activeProviderSession(args[0]);
      case "duplicate":
        return await runCauseEffect(store.duplicateAgent(args[0], args[1]));
      case "committedDuplication":
        return store.committedAgentDuplication(args[0], args[1]);
      case "commitDuplication":
        return await runCauseEffect(store.commitAgentDuplication(args[0], args[1], args[2], args[3]));
      case "saveReviewedProfile":
        return store.saveReviewedProfile(args[0], args[1]);
      case "commitReviewedProfile":
        return store.commitReviewedProfile(args[0], args[1], args[2], args[3]);
      default:
        throw new Error(`unknown op ${op}`);
    }
  }
}

const recorded = [];
for (const scenario of scenarios) recorded.push(await runScenario(scenario));
writeFileSync(join(out, "store-scenarios.json"), `${JSON.stringify({ scenarios: recorded }, null, 1)}\n`);
console.log(
  `recorded ${recorded.length} scenarios, ${recorded.reduce((sum, scenario) => sum + scenario.steps.length, 0)} steps`,
);
void Effect;
