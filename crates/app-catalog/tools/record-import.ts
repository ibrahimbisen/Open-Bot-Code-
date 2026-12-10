// biome-ignore-all lint: fixture recorder, run by hand with bun.
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
import { zipSync } from "fflate";
import { parseApplyAgentImportInput } from "../../../packages/contracts/src/ipc";
import { runCauseEffect } from "../../../src/backend/effect-boundary";
import { AgentImportService } from "../../../src/main/agent-import-service";

const here = dirname(fileURLToPath(import.meta.url));
const root = mkdtempSync(join(tmpdir(), "codebot-import-record-"));
const text = (value: string) => new TextEncoder().encode(value);
const png = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, 1, 2, 3]);
const skill = (name: string, description: string, body: string) =>
  text(`---\nname: ${name}\ndescription: ${description}\n---\n${body}\n`);

const manifest = {
  format: "codebot-agent-import",
  version: 1,
  source: { app: "grok-bot", exportedAt: "2026-11-02T10:00:00.000Z" },
  agents: [
    {
      key: "alpha",
      name: " Alpha ",
      title: "Writer",
      description: "Writes things.",
      avatar: "agents/alpha/avatar.png",
      skills: ["agents/alpha/skills/web/"],
      files: "agents/alpha/files",
      routines: [
        {
          name: "Daily",
          instruction: "Write the daily note.",
          timezone: "Asia/Tokyo",
          schedule: { kind: "interval", amount: 1, unit: "days", anchorAt: "2026-11-01T09:00:00.000Z" },
        },
        {
          name: "No zone",
          instruction: "x",
          timezone: "Nowhere/Zone",
          active: false,
          schedule: { kind: "custom", expression: "0 9 * * 1" },
        },
        { name: "Broken", schedule: { kind: "interval" } },
        7,
      ],
      memories: ["one", "  ", "two", "x".repeat(501), "three", "four"],
    },
    {
      key: "beta",
      name: "Beta",
      description: "",
      avatar: "agents/beta/avatar.png",
      skills: ["agents/beta/skills/web"],
    },
    { key: "gamma", name: "Gamma", description: "Fails." },
    {
      key: "delta",
      name: "Delta",
      title: null,
      description: "Rolls back.",
      skills: ["agents/delta/skills/good", "agents/delta/skills/fail"],
    },
  ],
  channels: [
    {
      key: "team",
      name: "Team",
      title: "The team",
      instructions: "Work together.",
      members: ["alpha", "beta", "zz", 4, "alpha"],
      lead: "zz",
      memories: ["Shared"],
      routines: [
        { name: "Sync", instruction: "Sync up.", schedule: { kind: "custom", expression: "0 9 * * *" } },
        { name: "bad", instruction: "Fails.", schedule: { kind: "custom", expression: "0 10 * * *" } },
      ],
    },
    { key: "solo", name: "Solo", members: ["gamma"], lead: "gamma" },
    { key: "empty", name: "Empty", members: [] },
  ],
};

const files: Record<string, Uint8Array> = {
  "export/codebot-import.json": text(JSON.stringify(manifest)),
  "export/agents/alpha/avatar.png": png,
  "export/agents/alpha/skills/web/SKILL.md": skill("Web", "Browse.", "Body A"),
  "export/agents/alpha/skills/web/notes/ref.md": text("reference"),
  "export/agents/alpha/files/notes.txt": text("new notes"),
  "export/agents/alpha/files/sub/a.md": text("# A"),
  "export/agents/alpha/files/node_modules/x.js": text("skipped"),
  "export/agents/beta/avatar.png": text("not an image"),
  "export/agents/beta/skills/web/SKILL.md": skill("Web", "Browse more.", "Body B"),
  "export/agents/delta/skills/good/SKILL.md": skill("Good", "Works.", "Good body"),
  "export/agents/delta/skills/fail/SKILL.md": skill("Fail", "Breaks.", "Fail body"),
};

const zips: Record<string, Uint8Array> = {
  main: zipSync(files),
  noManifest: zipSync({ "a/b.txt": text("x") }),
  badJson: zipSync({ "codebot-import.json": text("{ not json") }),
  notExport: zipSync({ "codebot-import.json": text(JSON.stringify({ format: "other" })) }),
  unsafe: zipSync({ "codebot-import.json": text("{}"), "x/../../evil.txt": text("x") }),
  missingSkill: zipSync({
    "codebot-import.json": text(
      JSON.stringify({
        ...manifest,
        agents: [{ key: "a", name: "A", description: "", skills: ["agents/a/skills/none"] }],
        channels: [],
      }),
    ),
  }),
  empty: zipSync({ "folder/": new Uint8Array() }),
  notZip: text("this is not a zip file at all"),
};

const log: unknown[] = [];
let agentCount = 0;
const libraryItems: Array<{ id: string; slug: string; name: string; version: number }> = [];
const workspaces: Record<string, string> = {};

function normalize(value: unknown): unknown {
  return JSON.parse(
    JSON.stringify(value)
      .split(root)
      .join("<root>")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "uuid"),
  );
}

const agents = {
  listAgents: () => [{ id: "existing", name: "ALPHA" }] as never,
  createAgentProfile: (input: Record<string, unknown>) => {
    log.push(["createAgentProfile", input]);
    if (input.name === "Gamma") return Effect.fail({ cause: new Error("Profile refused.") });
    agentCount += 1;
    const id = `agent-${agentCount}`;
    const workspacePath = join(root, "workspaces", id);
    mkdirSync(join(workspacePath, "imported"), { recursive: true });
    if (input.name === "Alpha") writeFileSync(join(workspacePath, "imported", "notes.txt"), "old notes");
    workspaces[id] = workspacePath;
    return Effect.succeed({ id, name: input.name, workspacePath } as never);
  },
  createRoutine: (input: unknown, options: unknown) => {
    log.push(["createRoutine", input, options]);
    if ((input as { name: string }).name === "No zone") throw new Error("Routine refused.");
  },
  createMemory: (input: unknown) => log.push(["createMemory", input]),
  memoryLimit: () => 3,
  initializeMemorySelection: (agentId: string) => log.push(["initializeMemorySelection", agentId]),
  setAvatar: (agentId: string, image: { mimeType: string; bytes: Uint8Array } | null) => {
    log.push(["setAvatar", agentId, image ? [image.mimeType, image.bytes.length] : null]);
    return Effect.succeed({ id: agentId, avatar: true } as never);
  },
  deleteAgent: (agentId: string) => {
    log.push(["deleteAgent", agentId]);
    return Effect.void as never;
  },
  channels: {
    command: (command: unknown, actor: unknown) => {
      log.push(["channelCommand", command, actor]);
      const draft = (command as { draft: { name: string } }).draft;
      return Effect.succeed({ id: "channel-1", name: draft.name } as never);
    },
  },
  createChannelMemory: (input: unknown) => log.push(["createChannelMemory", input]),
  createChannelRoutine: (input: unknown) => {
    log.push(["createChannelRoutine", input]);
    if ((input as { name: string }).name === "bad") throw new Error("Channel routine refused.");
  },
  deleteChannel: (channelId: string) => {
    log.push(["deleteChannel", channelId]);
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

const library = {
  list: () => Effect.succeed(libraryItems.map((item) => ({ ...item })) as never),
  create: (agentId: string, folder: string) => {
    const tree = folderFiles(join(workspaces[agentId]!, ...folder.split("/")));
    log.push(["libraryCreate", agentId, folder, tree]);
    const slug = folder.split("/").pop()!;
    if (slug === "fail") return Effect.fail({ cause: new Error("Library refused.") });
    const item = { id: `skill-${libraryItems.length + 1}`, slug, name: slug, version: 1 };
    libraryItems.push(item);
    return Effect.succeed(item as never);
  },
  revise: (agentId: string, id: string, revision: number, folder: string) => {
    log.push(["libraryRevise", agentId, id, revision, folder]);
    return Effect.succeed({ id, version: revision + 1 } as never);
  },
  withdraw: (id: string, revision: number) => {
    log.push(["libraryWithdraw", id, revision]);
    return Effect.void as never;
  },
};

const skills = {
  library: () => library as never,
  installLocal: (input: unknown) => {
    log.push(["installLocal", input]);
    return Effect.succeed(undefined);
  },
};

const service = new AgentImportService(
  agents as never,
  skills as never,
  () => ({ id: "owner", name: "You" }),
  () => "Europe/Berlin",
);

const zipPaths: Record<string, string> = {};
for (const [name, bytes] of Object.entries(zips)) {
  const path = join(root, `${name}.zip`);
  writeFileSync(path, bytes);
  zipPaths[name] = path;
}

const steps: unknown[] = [];
async function step(name: string, run: () => Promise<unknown>) {
  log.length = 0;
  try {
    const result = await run();
    steps.push(normalize({ name, result, log }));
  } catch (error) {
    steps.push(normalize({ name, error: error instanceof Error ? error.message : String(error), log }));
  }
}

for (const name of ["noManifest", "badJson", "notExport", "unsafe", "missingSkill", "empty", "notZip"])
  await step(`stage ${name}`, () => runCauseEffect(service.stage(zipPaths[name]!)));
await step("stage missing file", () => runCauseEffect(service.stage(join(root, "missing.zip"))));

let token = "";
await step("stage main", async () => {
  const preview = (await runCauseEffect(service.stage(zipPaths.main!))) as { token: string };
  token = preview.token;
  return preview;
});
await step("apply unknown key", () =>
  runCauseEffect(service.apply(parseApplyAgentImportInput({ token, keys: ["nope"], channelKeys: [] }))),
);
await step("apply closed", () =>
  runCauseEffect(service.apply(parseApplyAgentImportInput({ token, keys: ["alpha"], channelKeys: [] }))),
);
await step("stage main again", async () => {
  const preview = (await runCauseEffect(service.stage(zipPaths.main!))) as { token: string };
  token = preview.token;
  return preview;
});
await step("apply", () =>
  runCauseEffect(
    service.apply(
      parseApplyAgentImportInput({
        token,
        keys: ["alpha", "beta", "gamma", "delta"],
        channelKeys: ["team", "solo"],
      }),
    ),
  ),
);
const trees: Record<string, Record<string, string>> = {};
for (const [id, path] of Object.entries(workspaces)) if (existsSync(path)) trees[id] = folderFiles(path);
steps.push({ name: "workspaces", result: trees });

const fixture = {
  zips: Object.fromEntries(Object.entries(zips).map(([name, bytes]) => [name, Buffer.from(bytes).toString("base64")])),
  steps,
};
const out = join(here, "..", "tests", "fixtures", "agent-import.json");
mkdirSync(dirname(out), { recursive: true });
writeFileSync(out, `${JSON.stringify(fixture, null, 1)}\n`);
rmSync(root, { recursive: true, force: true });
console.log(`wrote ${steps.length} steps to ${out}`);
