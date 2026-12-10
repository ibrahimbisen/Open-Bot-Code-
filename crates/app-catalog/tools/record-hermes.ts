// biome-ignore-all lint: fixture recorder, run by hand with bun.
import {
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
import { runCauseEffect } from "../../../src/backend/effect-boundary";
import { HermesImportService } from "../../../src/main/hermes-import-service";

const here = dirname(fileURLToPath(import.meta.url));
const root = realpathSync(mkdtempSync(join(tmpdir(), "codebot-hermes-record-")));
const home = join(root, ".hermes");
const userData = join(root, "data");
mkdirSync(userData, { recursive: true });

/** The Hermes home of the recording, as `{ relative path: text }`; the Rust test writes the same files. */
const tree: Record<string, string> = {
  ".env": 'OPENROUTER_API_KEY=sk-or-secret\nexport GITHUB_TOKEN="ghp_secret"\n# NOTE=1\nOPENROUTER_API_KEY=again\n',
  "auth.json": '{"access_token":"secret"}',
  "state.db": "",
  "SOUL.md": `<!-- a comment -->\n# Persona\n\n${"First paragraph of a long persona. ".repeat(30)}\n\n${"Second paragraph that goes on. ".repeat(40)}\n`,
  "memories/MEMORY.md":
    "\uFEFFThe user writes British English.\r\n§\r\nReports go to ~/notes.\n§\n  \n§\n" + "x".repeat(501),
  "memories/USER.md": "Reports go to ~/notes.\n§\nThe user likes tea.",
  "config.yaml": [
    "model:",
    "  provider: openrouter",
    "  default: nousresearch/hermes-4-405b",
    "terminal:",
    "  backend: docker",
    "mcp_servers:",
    "  tracker:",
    "    command: npx",
    '    args: ["-y", "tracker-mcp", "--token", "abc", "API_KEY=def", "https://u:p@h.test/a#f"]',
    "    env:",
    "      TRACKER_TOKEN: secret",
    "    cwd: /work",
    "  remote:",
    "    url: https://mcp.example.com/v1/sse?key=secret",
    "    headers:",
    "      Authorization: Bearer secret",
    "  Taken:",
    "    command: taken-mcp",
    "  broken: 5",
    "  refused:",
    "    url: https://refused.example.com/x",
  ].join("\n"),
  "skills/notes/SKILL.md": "---\nname: notes\ndescription: Keeps notes.\n---\n\nWrite notes.\n",
  "skills/notes/ref/guide.md": "A guide.",
  "skills/tool/SKILL.md": "---\nname: tool\ndescription: Runs a tool.\n---\nRun it.\n",
  "skills/tool/scripts/run.sh": "#!/bin/sh\necho hi\n",
  "skills/leaky/SKILL.md": "---\nname: leaky\ndescription: Has a key file.\n---\n",
  "skills/leaky/.env": "KEY=secret",
  "skills/broken/SKILL.md": "no front matter",
  "skills/research/deep/SKILL.md": "---\nname: notes\ndescription: Another notes.\n---\nDup.\n",
  "skills/research/wide/SKILL.md": "---\nname: wide\ndescription: Wide search.\n---\nSearch wide.\n",
  "skills/builtin/SKILL.md": "---\nname: builtin\ndescription: Built in.\n---\n",
  "skills/export/SKILL.md": "---\nname: codebot-export\ndescription: Export.\n---\n",
  "skills/.hidden/SKILL.md": "---\nname: hidden\ndescription: Hidden.\n---\n",
  "skills/.bundled_manifest": "builtin:abc123\n\n",
  "cron/jobs.json": JSON.stringify({
    jobs: [
      {
        name: "Morning",
        prompt: "Write the morning brief.",
        schedule: { kind: "cron", expr: " 0 9 * * * " },
        deliver: "telegram:123,local",
      },
      { prompt: "Check the inbox\nand answer.", schedule: { kind: "interval", minutes: 90 }, state: "paused" },
      {
        name: "Daily",
        prompt: "Daily sum.",
        schedule: { kind: "interval", minutes: 2880 },
        enabled: false,
        deliver: "discord:9,origin",
      },
      { name: "Too often", prompt: "Spin.", schedule: { kind: "interval", minutes: 2 } },
      { name: "Later", prompt: "Party.", schedule: { kind: "once", run_at: "2031-03-04T05:06:00Z" } },
      { name: "Past", prompt: "Gone.", schedule: { kind: "once", run_at: "2001-01-01T00:00:00Z" } },
      { name: "Script", prompt: "x", script: "run.py", schedule: { kind: "cron", expr: "0 1 * * *" } },
      { name: "No agent", prompt: "x", no_agent: true, schedule: { kind: "cron", expr: "0 1 * * *" } },
      { name: "Fails", prompt: "Refused.", schedule: { kind: "cron", expr: "0 2 * * *" } },
      { name: "Bad cron", prompt: "x", schedule: { kind: "cron", expr: "0 1 * *" } },
      { prompt: "   " },
      "text",
    ],
  }),
  "profiles/coder/SOUL.md": "You review pull requests.",
  "profiles/coder/.env": "CODER_KEY=secret",
  "profiles/coder/config.yaml": 'model: "  gpt-coder  "\nmcp_servers:\n  tracker:\n    command: other\n',
  "profiles/coder/skills/one/SKILL.md": "---\nname: one\ndescription: One.\n---\nOne body.\n",
  "profiles/coder/cron/jobs.json": JSON.stringify([
    { name: "Review", prompt: "Review PRs.", schedule: { kind: "cron", expr: "0 8 * * 1-5" } },
  ]),
  "profiles/writer_bot/SOUL.md": "<!-- only a default -->\n# Hermes\n",
  "profiles/writer_bot/profile.yaml": "name: writer",
  "profiles/default/SOUL.md": "Ignored.",
  "profiles/Bad Name/SOUL.md": "Ignored.",
  "profiles/empty/notes.txt": "Not a profile.",
};

for (const [path, text] of Object.entries(tree)) {
  const full = join(home, ...path.split("/"));
  mkdirSync(dirname(full), { recursive: true });
  writeFileSync(full, text);
}

const log: unknown[] = [];
let created = 0;
let published = 0;
const workspaces: Record<string, string> = {};
const agentList: Array<Record<string, unknown>> = [];
const memories: Record<string, Array<{ text: string }>> = {};
const routines: Record<string, Array<{ name: string }>> = {};
const mcpServers = [{ name: "taken" }];
const libraryItems: Array<{ id: string; slug: string; version: number }> = [{ id: "lib-one", slug: "one", version: 3 }];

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

const agents = {
  listAgents: () => agentList.map((agent) => ({ ...agent })) as never,
  listMcpServers: () => mcpServers as never,
  createAgentProfile: (input: Record<string, unknown>) => {
    log.push(["createAgentProfile", input]);
    if (input.name === "Writer bot") return Effect.fail({ cause: new Error("Profile refused.") });
    created += 1;
    const id = `agent-${created}`;
    const workspacePath = join(root, "workspaces", id);
    mkdirSync(workspacePath, { recursive: true });
    workspaces[id] = workspacePath;
    const agent = { id, name: input.name, description: input.description, workspacePath };
    agentList.push(agent);
    return Effect.succeed({ ...agent } as never);
  },
  updateAgent: (input: Record<string, unknown>) => {
    log.push(["updateAgent", input]);
    const agent = agentList.find((candidate) => candidate.id === input.agentId)!;
    agent.description = input.description;
    agent.updated = true;
    return Effect.succeed({ ...agent } as never);
  },
  deleteAgent: (agentId: string) => {
    log.push(["deleteAgent", agentId]);
    return Effect.void as never;
  },
  createRoutine: (input: { agentId: string; name: string; schedule: { kind: string } }, options: unknown) => {
    const shown =
      input.schedule.kind === "interval" ? { ...input, schedule: { ...input.schedule, anchorAt: "<now>" } } : input;
    log.push(["createRoutine", shown, options]);
    if (input.name === "Fails") throw new Error("Routine refused.");
    (routines[input.agentId] ??= []).push({ name: input.name });
  },
  listRoutines: (agentId: string) => routines[agentId] ?? [],
  createMemory: (input: { agentId: string; text: string }) => {
    log.push(["createMemory", input]);
    (memories[input.agentId] ??= []).push({ text: input.text });
  },
  listMemories: (agentId: string) => memories[agentId] ?? [],
  memoryLimit: () => 3,
  initializeMemorySelection: (agentId: string) => log.push(["initializeMemorySelection", agentId]),
  saveMcpServer: (config: { name: string }) => {
    log.push(["saveMcpServer", config]);
    if (config.name === "refused") return Effect.fail({ cause: new Error("Server refused.") });
    mcpServers.push({ name: config.name });
    return Effect.succeed(undefined);
  },
};

const library = {
  list: () => Effect.succeed(libraryItems.map((item) => ({ ...item })) as never),
  create: (agentId: string, folder: string) => {
    log.push(["libraryCreate", agentId, folder, folderFiles(join(workspaces[agentId]!, ...folder.split("/")))]);
    published += 1;
    const item = { id: `lib-new-${published}`, slug: folder.split("/").pop()!, version: 1 };
    libraryItems.push(item);
    return Effect.succeed(item as never);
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
  library: () => library as never,
  installLocal: (input: { skillId: string }) => {
    log.push(["installLocal", input]);
    return input.skillId === "lib-new-2"
      ? Effect.fail({ cause: new Error("Install refused.") })
      : Effect.succeed(undefined);
  },
};

const service = new HermesImportService(
  agents as never,
  skills as never,
  join(userData, "codebot-hermes-imports-v1.json"),
  () => "Europe/Berlin",
);

function normalize(value: unknown): unknown {
  return JSON.parse(
    JSON.stringify(value ?? null)
      .split(root)
      .join("<root>")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "uuid"),
  );
}

const steps: unknown[] = [];
let token = "";
async function step(name: string, run: () => Promise<unknown>) {
  log.length = 0;
  try {
    const result = await run();
    steps.push(normalize({ name, result, log }));
  } catch (error) {
    steps.push(normalize({ name, error: error instanceof Error ? error.message : String(error), log }));
  }
}
const stage = async (path: string) => {
  const preview = (await runCauseEffect(service.stage(path))) as { token: string } | null;
  if (preview) token = preview.token;
  return preview;
};

await step("stage missing", () => stage(join(root, "missing")));
await step("stage profile folder", () => stage(join(home, "profiles", "empty")));
await step("stage", () => stage(home));
await step("apply wrong token", () => runCauseEffect(service.apply({ token: "nope", profiles: [] })));
await step("apply missing profile", () =>
  runCauseEffect(
    service.apply({
      token,
      profiles: [
        { key: "default", allow: [] },
        { key: "ghost", allow: [] },
      ],
    }),
  ),
);
await step("apply", () =>
  runCauseEffect(
    service.apply({
      token,
      profiles: [
        { key: "default", allow: ["skill:tool", "mcp:tracker", "mcp:remote", "mcp:Taken", "mcp:refused"] },
        { key: "coder", allow: ["mcp:tracker"] },
        { key: "writer_bot", allow: [] },
      ],
    }),
  ),
);
await step("apply closed", () => runCauseEffect(service.apply({ token, profiles: [] })));
await step("links", async () => JSON.parse(readFileSync(join(userData, "codebot-hermes-imports-v1.json"), "utf8")));
await step("stage again", () => stage(home));
await step("apply again", () =>
  runCauseEffect(
    service.apply({
      token,
      profiles: [
        { key: "default", allow: [] },
        { key: "coder", allow: [] },
      ],
    }),
  ),
);
await step("discard", async () => {
  await stage(home);
  await runCauseEffect(service.discard("other"));
  const kept = await runCauseEffect(service.apply({ token, profiles: [] }));
  await stage(home);
  await runCauseEffect(service.discard(token));
  return kept;
});
await step("discarded", () => runCauseEffect(service.apply({ token, profiles: [] })));
writeFileSync(join(userData, "codebot-hermes-imports-v1.json"), "{ damaged");
await step("damaged links", () => stage(home));
const files: Record<string, Record<string, string>> = {};
for (const [id, path] of Object.entries(workspaces)) files[id] = folderFiles(path);
steps.push(normalize({ name: "workspaces", result: files }));

const out = join(here, "..", "tests", "fixtures", "hermes-import.json");
mkdirSync(dirname(out), { recursive: true });
writeFileSync(out, `${JSON.stringify({ tree, steps }, null, 1)}\n`);
rmSync(root, { recursive: true, force: true });
console.log(`wrote ${steps.length} steps to ${out}`);
