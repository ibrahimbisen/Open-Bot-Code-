// biome-ignore-all lint: fixture recorder, run by hand with bun.
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import { zipSync } from "fflate";
import { isAgentTemplateCardPng } from "../../../packages/contracts/src/ipc";
import { runCauseEffect } from "../../../src/backend/effect-boundary";
import { AgentMarketplaceService } from "../../../src/main/agent-marketplace-service";
import { AgentTemplateService } from "../../../src/main/agent-template-service";
import { CentralAuthOperationError } from "../../../src/main/central-auth-effects";
import {
  parseInstallMarketplaceAgent,
  parseMarketplaceAgentQuery,
  parseSubmitMarketplaceAgent,
} from "../../../src/main/ipc/app-inputs";
import { isObject, requireString } from "../../../src/main/ipc/validation";

const here = dirname(fileURLToPath(import.meta.url));
const root = mkdtempSync(join(tmpdir(), "codebot-marketplace-record-"));
const API = "https://api.example.test";
const text = (value: string) => new TextEncoder().encode(value);
const base64 = (bytes: Uint8Array) => Buffer.from(bytes).toString("base64");
const png = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52, 1, 2]);
const T1 = "TemplateOne_abcdefghij";
const T2 = "TemplateTwo_abcdefghij";
const T3 = "TemplateTre_abcdefghij";
const NOW_ISO = "2026-11-01T09:00:00.000Z";
const interval = { kind: "interval", amount: 1, unit: "days", anchorAt: "2026-10-01T09:00:00.000Z" };
const custom = { kind: "custom", expression: "0 9 * * 1" };
const once = { kind: "once", at: "2026-12-24T09:00:00.000Z" };
const skillMarkdown = (name: string, body: string) => `---\nname: ${name}\ndescription: ${name} skill.\n---\n${body}\n`;

const summary = (id: string, extra: Record<string, unknown> = {}) => ({
  id,
  name: `Agent ${id}`,
  title: "Helper",
  description: `Helps with ${id}.`,
  creatorName: "Maker",
  creatorAvatarUrl: null,
  category: "design",
  version: 2,
  installs: 10,
  featured: false,
  avatarSeed: "seed-1",
  avatarHue: 215,
  avatarUrl: null,
  skillCount: 1,
  routineCount: 2,
  activeRoutineCount: 1,
  updatedAt: NOW_ISO,
  ...extra,
});
const skill = (skillId: string) => ({
  skillId,
  versionId: `${skillId}-v`,
  slug: skillId,
  name: skillId.toUpperCase(),
  version: 3,
});
const detail = (id: string, extra: Record<string, unknown> = {}) => ({
  ...summary(id),
  versionId: "v2",
  cardUrl: null,
  skills: [skill("s-new"), skill("s-keep"), skill("s-mod")],
  routines: [
    { name: "Daily", instruction: "Go.", active: true, schedule: interval },
    { name: "Weekly", instruction: "Plan.", active: false, schedule: custom },
  ],
  ...extra,
});
const submission = (agentId: string, extra: Record<string, unknown> = {}) => ({
  id: `sub-${agentId}`,
  agentId,
  category: "design",
  showCreatorAvatar: true,
  name: "Writer",
  title: "Editor",
  description: "Writes.",
  version: 1,
  status: "pending",
  rejectionNote: null,
  avatarSeed: "seed-1",
  avatarHue: null,
  avatarUrl: "/media/sub.png",
  skillCount: 1,
  routineCount: 1,
  activeRoutineCount: 1,
  createdAt: NOW_ISO,
  ...extra,
});
const templateDetail = (id: string, extra: Record<string, unknown> = {}) => ({
  id,
  name: " Template ",
  title: "Guide",
  description: " Guides. ",
  avatarSeed: "seed-2",
  avatarHue: null,
  creatorName: "Maker",
  updatedAt: NOW_ISO,
  avatarUrl: "/media/t.png",
  skills: [
    { kind: "marketplace", skillId: "m1", versionId: "m1-v", slug: "m1", name: "M1", version: 1 },
    { kind: "embedded", slug: "same", name: "Same", markdown: skillMarkdown("same", "Same body") },
    { kind: "embedded", slug: "changed", name: "Changed", markdown: skillMarkdown("changed", "New body") },
    { kind: "embedded", slug: "fresh", name: "Fresh", markdown: skillMarkdown("fresh", "Fresh body") },
    { kind: "embedded", slug: "codebot-data", name: "Data", markdown: skillMarkdown("codebot-data", "Managed") },
  ],
  routines: [{ name: "Daily", instruction: "Go.", active: true, schedule: interval }],
  ...extra,
});

const responses: Record<string, { json?: unknown; fail?: string; bytes?: string }> = {
  "GET /v1/marketplace/agents/?": {
    json: {
      agents: [summary("L1", { creatorAvatarUrl: "/media/c.png", avatarUrl: "/media/a.png" }), summary("L2")],
      nextCursor: "next",
    },
  },
  "GET /v1/marketplace/agents/?query=xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx&category=design&featured=true&verified=false&sort=installs&cursor=c+1%26x&limit=5":
    { json: { agents: [], nextCursor: null } },
  "GET /v1/marketplace/agents/?category=research": { json: { agents: [{ id: 3 }], nextCursor: null } },
  "GET /v1/marketplace/agents/L1": { json: detail("L1", { avatarUrl: "/media/l1.png", creatorAvatarUrl: "" }) },
  "GET /v1/marketplace/agents/a%2Fb%20c": { fail: "Listing not found." },
  "GET /v1/marketplace/agents/a2/listing": { json: detail("L1", { avatarUrl: null }) },
  "GET /v1/marketplace/agents/mine": {
    json: [submission("L1"), submission("L2", { avatarUrl: null, status: "approved" })],
  },
  "POST /v1/marketplace/agents/": { json: submission("L1") },
  "GET /v1/marketplace/agents/L1/listing": { json: detail("L1", { avatarUrl: "/media/l1.png" }) },
  "GET /v1/marketplace/agents/L2/listing": { json: detail("L2", { avatarUrl: "/media/bad.png" }) },
  "GET /v1/marketplace/agents/L3/listing": { json: detail("L3", { skills: [skill("s-ok"), skill("s-fail")] }) },
  "GET /v1/marketplace/agents/L4/listing": { json: { id: "L4" } },
  "GET /v1/marketplace/agents/L5/listing": { fail: "Network down." },
  "GET /v1/marketplace/agents/L6/listing": {
    json: detail("L6", {
      skills: [],
      routines: [
        { name: "First", instruction: "One.", active: true, schedule: custom },
        { name: "Boom", instruction: "Two.", active: true, schedule: custom },
      ],
    }),
  },
  "GET /v1/marketplace/agents/L7/listing": { json: detail("L7", { skills: [], routines: [] }) },
  "POST /v1/marketplace/agents/L1/install": { json: { installed: true } },
  "POST /v1/marketplace/agents/L7/install": { fail: "Receipt refused." },
  "GET /media/l1.png": { bytes: base64(png) },
  "GET /media/bad.png": { bytes: base64(text("not an image")) },
  "GET /media/t.png": { bytes: base64(png) },
  "GET /v1/agent-templates/mine": { json: [{ id: T1, sourceAgentId: "a1", updatedAt: NOW_ISO, extra: true }] },
  "POST /v1/agent-templates/": { json: { id: T1, sourceAgentId: "a1", updatedAt: "2026-11-02T00:00:00.000Z" } },
  [`DELETE /v1/agent-templates/${T1}`]: { json: { deleted: true } },
  [`GET /v1/agent-templates/${T2}`]: { json: templateDetail(T2) },
  [`GET /v1/agent-templates/${T3}`]: {
    json: templateDetail(T3, {
      avatarUrl: null,
      skills: [
        { kind: "embedded", slug: "fresh", name: "Fresh", markdown: skillMarkdown("fresh", "Fresh body") },
        { kind: "embedded", slug: "fail", name: "Fail", markdown: skillMarkdown("fail", "Fail body") },
      ],
    }),
  },
};

const log: unknown[] = [];
const decodeJson = (value: string) => JSON.parse(value);

function formFields(form: FormData): unknown[] {
  const out: unknown[] = [];
  for (const [name, value] of form.entries()) {
    if (typeof value === "string") out.push([name, name === "snapshot" ? decodeJson(value) : value]);
    else out.push([name, { type: value.type, fileName: value.name, size: value.size }]);
  }
  return out;
}

const makeAuth = (request: string, download: string, timed: boolean) => ({
  requestAuthorized<T>(path: string, init: RequestInit, decoder: (value: unknown) => T, timeoutMs?: number) {
    const method = init.method ?? "GET";
    const body =
      init.body instanceof FormData
        ? { form: formFields(init.body) }
        : typeof init.body === "string"
          ? { json: decodeJson(init.body) }
          : null;
    log.push(timed ? [request, method, path, body, timeoutMs ?? null] : [request, method, path, body]);
    const answer = responses[`${method} ${path}`];
    if (!answer || answer.fail !== undefined)
      return Effect.fail(
        new CentralAuthOperationError({ cause: new Error(answer?.fail ?? `Unexpected ${method} ${path}`) }),
      );
    try {
      return Effect.succeed(decoder(answer.json));
    } catch (error) {
      return Effect.fail(new CentralAuthOperationError({ cause: error }));
    }
  },
  downloadAuthorized(path: string) {
    log.push([download, path]);
    const answer = responses[`GET ${path.replace(API, "")}`];
    if (!answer?.bytes)
      return Effect.fail(new CentralAuthOperationError({ cause: new Error(`Unexpected download ${path}`) }));
    return Effect.succeed(new Uint8Array(Buffer.from(answer.bytes, "base64")));
  },
  resolveApiUrl: (path: string) => new URL(path, API).href,
});
const auth = makeAuth("request", "download", true);
/** `LocalServerMarketplace` of a local server child: the desktop app's relay (no time limit of the caller). */
const relay = makeAuth("relay-request", "relay-download", false);

const avatarPath = join(root, "avatar.png");
writeFileSync(avatarPath, png);
const workspaces: Record<string, string> = {};
const workspace = (id: string) => {
  const path = join(root, "workspaces", id);
  mkdirSync(path, { recursive: true });
  workspaces[id] = path;
  return path;
};
const agentSummary = (id: string, extra: Record<string, unknown> = {}) => ({
  id,
  name: `Local ${id}`,
  title: "Editor",
  description: "Writes the notes.",
  avatarSeed: "seed-9",
  avatarHue: 30,
  avatarUrl: `codebot-avatar://${id}`,
  updatedAt: NOW_ISO,
  workspacePath: workspace(id),
  ...extra,
});
const world = {
  agents: [
    agentSummary("a1"),
    agentSummary("a2", {
      marketplaceSource: {
        listingId: "L1",
        versionId: "v1",
        version: 1,
        skillIds: ["s-old", "s-keep", "s-mod"],
        routineIds: ["r-old"],
      },
    }),
    agentSummary("a3", {
      marketplaceSource: { listingId: "L1", versionId: "v2", version: 2, skillIds: [], routineIds: [] },
    }),
    agentSummary("a4", {
      marketplaceSource: { listingId: "L9", versionId: "v1", version: 1, skillIds: [], routineIds: [] },
    }),
    agentSummary("a5", {
      marketplaceSource: { listingId: "L6", versionId: "old", version: 1, skillIds: [], routineIds: ["r-keep"] },
    }),
    agentSummary("a6", { title: "", avatarHue: null }),
    agentSummary("a7", { description: "  " }),
    agentSummary("a8"),
  ],
  routines: {
    a1: [
      { id: "r1", name: "Daily", instruction: "Write.", active: true, trigger: { schedule: interval } },
      { id: "r2", name: "Weekly", instruction: "Plan.", active: false, trigger: { schedule: custom } },
      { id: "r3", name: "Once", instruction: "Party.", active: true, trigger: { schedule: once } },
    ],
    a8: [
      {
        id: "r4",
        name: "Leak",
        instruction: "Use ghp_abcdefghijklmnopqrstuvwxyz0123456789 now.",
        active: true,
        trigger: { schedule: custom },
      },
    ],
  } as Record<string, unknown[]>,
  avatars: { a1: { path: avatarPath, mimeType: "image/png" } } as Record<string, unknown>,
  installed: {
    a2: [
      { skillId: "s-mod", state: "modified" },
      { skillId: "s-keep", state: "current" },
    ],
  } as Record<string, unknown[]>,
  publishable: { a1: [skill("p1")], a6: [], a2: [], a8: [] } as Record<string, unknown[]>,
  templateSkills: {
    a1: [
      { kind: "marketplace", skillId: "m1", versionId: "m1-v", slug: "m1", name: "M1", version: 1 },
      { kind: "embedded", slug: "notes", name: "Notes", markdown: skillMarkdown("notes", "Take notes") },
    ],
    a7: [],
    a8: [],
  } as Record<string, unknown[]>,
  library: [
    { id: "lib-same", slug: "same", name: "Same", version: 2 },
    { id: "lib-changed", slug: "changed", name: "Changed", version: 4 },
  ],
  bundles: {
    "lib-same:2": base64(zipSync({ "SKILL.md": text(skillMarkdown("same", "Same body")) })),
    "lib-changed:4": base64(zipSync({ "SKILL.md": text(skillMarkdown("changed", "Old body")) })),
  } as Record<string, string>,
};

let created = 0;
let routineCount = 0;
const routineLog = (input: { schedule: { kind: string; anchorAt?: string } }) =>
  input.schedule.kind === "interval" ? { ...input, schedule: { ...input.schedule, anchorAt: "<now>" } } : input;

const agents = {
  listAgents: () => world.agents as never,
  listRoutines: (agentId: string) => (world.routines[agentId] ?? []) as never,
  resolveAvatar: (agentId: string) => (world.avatars[agentId] ?? null) as never,
  createAgentProfile: (input: Record<string, unknown>) => {
    log.push(["createAgentProfile", input]);
    created += 1;
    const id = `new-${created}`;
    return Effect.succeed({ id, name: input.name, workspacePath: workspace(id) } as never);
  },
  updateAgent: (input: Record<string, unknown>) => {
    log.push(["updateAgent", input]);
    return Effect.succeed({ id: input.agentId, updated: true } as never);
  },
  setAvatar: (agentId: string, image: { mimeType: string; bytes: Uint8Array } | null) => {
    log.push(["setAvatar", agentId, image ? [image.mimeType, base64(image.bytes)] : null]);
    return Effect.succeed({ id: agentId, avatar: image !== null } as never);
  },
  createRoutine: (input: { name: string; schedule: { kind: string } }, options: unknown) => {
    log.push(["createRoutine", routineLog(input as never), options]);
    if (input.name === "Boom") throw new Error("Routine refused.");
    routineCount += 1;
    return { id: `routine-${routineCount}` };
  },
  deleteRoutine: (input: unknown, options: unknown) => {
    log.push(["deleteRoutine", input, options]);
    return Effect.void as never;
  },
  setMarketplaceSource: (agentId: string, source: unknown) => {
    log.push(["setMarketplaceSource", agentId, source]);
    return { id: agentId, marketplaceSource: source } as never;
  },
  deleteAgent: (agentId: string) => {
    log.push(["deleteAgent", agentId]);
    return Effect.void as never;
  },
};

function folderFiles(folder: string): Record<string, string> {
  const out: Record<string, string> = {};
  const walk = (path: string) => {
    for (const name of readdirSync(path).sort()) {
      const full = join(path, name);
      if (statSync(full).isDirectory()) walk(full);
      else out[relative(folder, full).split("\\").join("/")] = readFileSync(full, "utf8");
    }
  };
  walk(folder);
  return out;
}

const failure = (message: string) => Effect.fail({ cause: new Error(message) } as never);
let published = 0;
const library = {
  list: () => Effect.succeed(world.library.map((item) => ({ ...item })) as never),
  bundle: (id: string, revision: number) => {
    log.push(["libraryBundle", id, revision]);
    return Effect.succeed(new Uint8Array(Buffer.from(world.bundles[`${id}:${revision}`]!, "base64")) as never);
  },
  create: (agentId: string, folder: string) => {
    log.push(["libraryCreate", agentId, folder, folderFiles(join(workspaces[agentId]!, ...folder.split("/")))]);
    if (folder.endsWith("/fail")) return failure("Library refused.");
    published += 1;
    return Effect.succeed({ id: `lib-new-${published}`, version: 1 } as never);
  },
  revise: (agentId: string, id: string, revision: number, folder: string) => {
    log.push([
      "libraryRevise",
      agentId,
      id,
      revision,
      folder,
      folderFiles(join(workspaces[agentId]!, ...folder.split("/"))),
    ]);
    return Effect.succeed({ id, version: revision + 1 } as never);
  },
  withdraw: (id: string, revision: number) => {
    log.push(["libraryWithdraw", id, revision]);
    return Effect.void as never;
  },
};

const skills = {
  listInstalled: (agentId: string) => Effect.succeed((world.installed[agentId] ?? []) as never),
  listPublishable: (agentId: string) =>
    world.publishable[agentId]
      ? Effect.succeed(world.publishable[agentId] as never)
      : failure("Skills are not readable."),
  listTemplateSkills: (agentId: string) =>
    world.templateSkills[agentId]
      ? Effect.succeed(world.templateSkills[agentId] as never)
      : failure("Template skills failed."),
  installVersion: (input: { skillId: string }) => {
    log.push(["installVersion", input]);
    return input.skillId === "s-fail" ? failure("Skill install failed.") : Effect.succeed(undefined);
  },
  uninstall: (input: unknown) => {
    log.push(["uninstall", input]);
    return Effect.void as never;
  },
  installLocal: (input: unknown) => {
    log.push(["installLocal", input]);
    return Effect.succeed(undefined);
  },
  library: () => library as never,
};

// The two parsers of `agent-template-handlers.ts`, copied: that module loads Electron's `ipcMain`.
function parseInstallAgentTemplate(input: unknown) {
  if (!isObject(input)) throw new Error("Invalid agent installation.");
  const record = input;
  return {
    templateId: requireString(record.templateId, "templateId"),
    timezone: requireString(record.timezone, "timezone", 255),
    expectedUpdatedAt: requireString(record.expectedUpdatedAt, "expectedUpdatedAt", 64),
  };
}

function parsePublishAgentTemplate(input: unknown) {
  if (!isObject(input)) throw new Error("Invalid agent publication.");
  const record = input;
  const card = record.card;
  if (card !== null && !(card instanceof Uint8Array && isAgentTemplateCardPng(card)))
    throw new Error(sourceText("error.marketplace.shareCardInvalid"));
  return { agentId: requireString(record.agentId, "agentId"), card: card as Uint8Array | null };
}

let marketplace = new AgentMarketplaceService(auth as never, agents as never, skills as never);
let templates = new AgentTemplateService(auth as never, agents as never, skills as never);
const nullish =
  <T>(decode: (value: unknown) => T) =>
  (value: unknown) =>
    value === null || value === undefined ? undefined : decode(value);
const id = (field: string) => (value: unknown) => requireString(value, field);

const channels: Record<string, (payload: unknown) => Promise<unknown>> = {
  "marketplace-agents:list": (payload) =>
    runCauseEffect(marketplace.list(nullish(parseMarketplaceAgentQuery)(payload))),
  "marketplace-agents:get": (payload) => runCauseEffect(marketplace.get(id("agentId")(payload))),
  "marketplace-agents:get-listing": (payload) => runCauseEffect(marketplace.getListing(id("agentId")(payload))),
  "marketplace-agents:list-mine": () => runCauseEffect(marketplace.listMine()),
  "marketplace-agents:preview": (payload) => runCauseEffect(marketplace.preview(id("agentId")(payload))),
  "marketplace-agents:submit": (payload) => runCauseEffect(marketplace.submit(parseSubmitMarketplaceAgent(payload))),
  "marketplace-agents:install": (payload) => runCauseEffect(marketplace.install(parseInstallMarketplaceAgent(payload))),
  "agent-templates:preview": (payload) => runCauseEffect(templates.preview(id("agentId")(payload))),
  "agent-templates:publish": (payload) => runCauseEffect(templates.publish(parsePublishAgentTemplate(payload))),
  "agent-templates:unpublish": (payload) => runCauseEffect(templates.unpublish(id("agentId")(payload))),
  "agent-templates:get": (payload) => runCauseEffect(templates.get(id("templateId")(payload))),
  "agent-templates:install": (payload) => runCauseEffect(templates.install(parseInstallAgentTemplate(payload))),
};

const card = {
  $bytes: base64(
    new Uint8Array([
      0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52, 0, 0, 4, 176, 0, 0, 2, 118,
      8, 6,
    ]),
  ),
};
const calls: Array<[string, unknown]> = [
  ["marketplace-agents:list", null],
  [
    "marketplace-agents:list",
    {
      query: "x".repeat(120),
      category: "design",
      featured: true,
      verified: false,
      sort: "installs",
      cursor: "c 1&x",
      limit: 5,
      extra: 1,
    },
  ],
  ["marketplace-agents:list", { category: "research" }],
  ["marketplace-agents:list", { category: "nope" }],
  ["marketplace-agents:list", { sort: "name" }],
  ["marketplace-agents:list", { verified: "yes" }],
  ["marketplace-agents:list", "text"],
  ["marketplace-agents:get", "L1"],
  ["marketplace-agents:get", "a/b c"],
  ["marketplace-agents:get", ""],
  ["marketplace-agents:get", 5],
  ["marketplace-agents:get-listing", "a2"],
  ["marketplace-agents:list-mine", null],
  ["marketplace-agents:preview", "a1"],
  ["marketplace-agents:preview", "missing"],
  ["marketplace-agents:preview", "a7"],
  ["marketplace-agents:submit", { agentId: "a1", category: "design", showCreatorAvatar: false, listingId: "L1" }],
  ["marketplace-agents:submit", { agentId: "a6" }],
  ["marketplace-agents:submit", { agentId: "a1", category: "bad" }],
  ["marketplace-agents:submit", { agentId: "a1", showCreatorAvatar: "yes" }],
  ["marketplace-agents:install", { listingId: "L1", timezone: "Bad/Zone", receiptId: "r1" }],
  ["marketplace-agents:install", { listingId: "L1", timezone: "Europe/Berlin", receiptId: "r1" }],
  ["marketplace-agents:install", { listingId: "L1", agentId: "a2", timezone: "Asia/Tokyo", receiptId: "r2" }],
  ["marketplace-agents:install", { listingId: "L1", agentId: "a3", timezone: "UTC", receiptId: "r3" }],
  ["marketplace-agents:install", { listingId: "L1", agentId: "missing", timezone: "UTC", receiptId: "r4" }],
  ["marketplace-agents:install", { listingId: "L1", agentId: "a4", timezone: "UTC", receiptId: "r5" }],
  ["marketplace-agents:install", { listingId: "L2", timezone: "UTC", receiptId: "r6" }],
  ["marketplace-agents:install", { listingId: "L3", timezone: "UTC", receiptId: "r7" }],
  ["marketplace-agents:install", { listingId: "L4", timezone: "UTC", receiptId: "r8" }],
  ["marketplace-agents:install", { listingId: "L5", timezone: "UTC", receiptId: "r9" }],
  ["marketplace-agents:install", { listingId: "L6", agentId: "a5", timezone: "UTC", receiptId: "r10" }],
  ["marketplace-agents:install", { listingId: "L7", timezone: "UTC", receiptId: "r11" }],
  ["marketplace-agents:install", { listingId: "L1", timezone: "UTC" }],
  ["marketplace-agents:install", null],
  ["agent-templates:preview", "a1"],
  ["agent-templates:preview", "a6"],
  ["agent-templates:preview", "missing"],
  ["agent-templates:publish", { agentId: "a1", card }],
  ["agent-templates:publish", { agentId: "a1", card: null }],
  ["agent-templates:publish", { agentId: "a1", card: { $bytes: base64(text("not png")) } }],
  ["agent-templates:publish", { agentId: "a1" }],
  ["agent-templates:publish", { agentId: "a7", card: null }],
  ["agent-templates:publish", { agentId: "a8", card: null }],
  ["agent-templates:publish", { agentId: "a6", card: null }],
  ["agent-templates:publish", "a1"],
  ["agent-templates:unpublish", "a1"],
  ["agent-templates:unpublish", "a6"],
  ["agent-templates:get", T2],
  ["agent-templates:get", "short"],
  ["agent-templates:install", { templateId: T2, timezone: "Europe/Berlin", expectedUpdatedAt: NOW_ISO }],
  ["agent-templates:install", { templateId: T2, timezone: "Europe/Berlin", expectedUpdatedAt: "older" }],
  ["agent-templates:install", { templateId: T2, timezone: "Nowhere", expectedUpdatedAt: NOW_ISO }],
  ["agent-templates:install", { templateId: T3, timezone: "UTC", expectedUpdatedAt: NOW_ISO }],
  ["agent-templates:install", { templateId: T2, timezone: "UTC" }],
];

function toWire(value: unknown): unknown {
  return JSON.parse(
    JSON.stringify(value, (_key, entry) => (entry instanceof Uint8Array ? { $bytes: base64(entry) } : entry))
      .split(root)
      .join("<root>"),
  );
}

function fromWire(value: unknown): unknown {
  if (value && typeof value === "object" && !Array.isArray(value)) {
    const record = value as Record<string, unknown>;
    if (typeof record.$bytes === "string" && Object.keys(record).length === 1)
      return new Uint8Array(Buffer.from(record.$bytes, "base64"));
    return Object.fromEntries(Object.entries(record).map(([key, entry]) => [key, fromWire(entry)]));
  }
  return value;
}

const steps: unknown[] = [];
async function run(list: Array<[string, unknown]>, child: boolean) {
  for (const [channel, payload] of list) {
    log.length = 0;
    const step: Record<string, unknown> = { channel, payload, ...(child ? { child } : {}) };
    try {
      const result = await channels[channel]!(fromWire(payload));
      steps.push(toWire({ ...step, result: result ?? null, log }));
    } catch (error) {
      steps.push(toWire({ ...step, error: error instanceof Error ? error.message : String(error), log }));
    }
  }
}
await run(calls, false);
marketplace = new AgentMarketplaceService(relay as never, agents as never, skills as never);
templates = new AgentTemplateService(auth as never, agents as never, skills as never, relay as never);
await run(
  [
    ["marketplace-agents:list", null],
    ["marketplace-agents:get", "L1"],
    ["marketplace-agents:list-mine", null],
    ["marketplace-agents:submit", { agentId: "a1", category: "design" }],
    ["marketplace-agents:install", { listingId: "L1", timezone: "UTC", receiptId: "c1" }],
    ["marketplace-agents:install", { listingId: "L7", timezone: "UTC", receiptId: "c2" }],
    ["agent-templates:preview", "a1"],
    ["agent-templates:publish", { agentId: "a1", card: null }],
    ["agent-templates:unpublish", "a1"],
    ["agent-templates:get", T2],
    ["agent-templates:install", { templateId: T2, timezone: "UTC", expectedUpdatedAt: NOW_ISO }],
  ],
  true,
);
const leftovers: Record<string, Record<string, string>> = {};
for (const [agentId, path] of Object.entries(workspaces)) {
  const files = folderFiles(path);
  if (Object.keys(files).length) leftovers[agentId] = files;
}
steps.push({ channel: "workspaces", result: leftovers });

const out = join(here, "..", "tests", "fixtures", "marketplace.json");
mkdirSync(dirname(out), { recursive: true });
writeFileSync(out, `${JSON.stringify(toWire({ api: API, world, responses, steps }), null, 1)}\n`);
rmSync(root, { recursive: true, force: true });
console.log(`wrote ${steps.length} steps to ${out}`);
