// biome-ignore-all lint: a recording tool for the Rust tests; it feeds the TS app deliberately wrong shapes (`as never`, open records).
// biome-ignore-all plugin: same.
// Writes the instance transfer fixtures that the Rust tests compare with (crates/instance-transfer/tests/fixtures/):
// the manifests of instance-transfer-manifest.ts as `decodeTransferManifest` reads them, and the copy to a joined
// server of instance-transfer-copy.ts (`copyManifestBytes`, `copyTransfer`).
// The zips of the export (`writeZipEffect`: fflate's `Zip` with `ZipPassThrough` entries) are written at a fixed
// time in UTC.
// Run from the repository with Node 22.5 or newer (the service needs `node:sqlite`):
// node node_modules/.bin/tsx crates/instance-transfer/tools/transfer-fixtures.ts
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  isRoutineSchedule,
  parseApplyInstanceTransferInput,
  parseCopyInstanceAgentsInput,
  parseExportInstanceInput,
} from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { Zip, ZipPassThrough, zipSync } from "fflate";
import { copyManifestBytes, copyTransfer } from "../../../packages/team-client/src/instance-transfer-copy";
import { decodeTransferManifest } from "../../../src/main/instance-transfer-manifest";
import {
  applyPreferences,
  hiddenAgentWasStopped,
  readPreferences,
} from "../../../src/main/instance-transfer-preferences";
import { decodeRuns, transferRuns } from "../../../src/main/instance-transfer-runs";
import { createRedaction } from "../../../src/main/instance-transfer-service";
import { stringPayload } from "../../../src/main/ipc/validation";

const out = join(import.meta.dirname, "../tests/fixtures");
const emoji = "\u{1F600}";

const routine = (key: string, extra: Record<string, unknown> = {}) => ({
  key,
  name: `Routine ${key}`,
  instruction: "Check the inbox.",
  active: true,
  timezone: "Europe/Berlin",
  schedule: { kind: "daily", time: "09:30" },
  ...extra,
});

const agent = (key: string, extra: Record<string, unknown> = {}) => ({
  key,
  name: `Agent ${key}`,
  title: "Helper",
  description: "Does things.",
  avatarSeed: "seed-1",
  avatarHue: 30,
  avatar: null,
  provider: "claude",
  model: "claude-sonnet",
  reasoningEffort: "high",
  notifications: true,
  skills: [],
  files: null,
  routines: [],
  memories: [],
  ...extra,
});

const settings = (extra: Record<string, unknown> = {}) => ({
  mcpServers: [],
  customProviders: [],
  customAgents: [],
  sidebarSections: [],
  routineFlows: [],
  ...extra,
});

const mcp = (extra: Record<string, unknown> = {}) => ({
  id: "files",
  name: "Files",
  transport: "stdio",
  enabled: true,
  command: "npx",
  args: ["-y", "server"],
  env: [{ key: "TOKEN", value: "" }],
  envPassthrough: [],
  workingDirectory: "",
  url: "",
  headers: [],
  ...extra,
});

const channel = (key: string, extra: Record<string, unknown> = {}) => ({
  key,
  name: `Channel ${key}`,
  title: "",
  instructions: "",
  members: ["alpha"],
  lead: null,
  image: null,
  archived: false,
  memories: [],
  routines: [],
  ...extra,
});

const file = (extra: Record<string, unknown> = {}) => ({
  format: "codebot-instance-transfer",
  version: 1,
  source: { appVersion: "1.2.3", exportedAt: "2026-03-01T10:00:00.000Z" },
  agents: [agent("alpha")],
  settings: null,
  shared: null,
  signedIn: ["claude"],
  ...extra,
});

const full = file({
  agents: [
    agent("alpha", {
      extra: "dropped",
      avatarColor: "#ff0000",
      chatColor: "blue",
      avatar: "agents/alpha/avatar.png",
      busyMessageMode: "steer",
      taskLimit: 2,
      skills: ["agents/alpha/skills/one", "agents/alpha/skills/two"],
      files: "agents/alpha/files",
      history: "agents/alpha/history.json",
      routines: [
        routine("r1", { limitPolicy: "skip", missedPolicy: "run-once", runIn: "thread", runs: [{ id: 1 }] }),
        routine("r2", { schedule: { kind: "hourly", minute: 15 }, unknown: 1 }),
      ],
      oneTimeRoutines: [routine("once", { active: false })],
      memories: [{ text: "Likes tea." }, { text: `Emoji ${emoji}`, inclusion: "searchable", more: true }],
      preferences: { theme: { a: [1, 2] } },
      webhookRoutines: [{ any: "thing" }],
    }),
    agent("beta", { provider: "codex", avatarHue: null, reasoningEffort: "none" }),
  ],
  settings: settings({
    mcpServers: [mcp()],
    customProviders: [
      {
        id: "local",
        name: "Local",
        baseUrl: "http://localhost:1234",
        models: [{ id: "m", name: "", contextWindow: 1000, reasoningEfforts: ["low"], inputs: ["text"], x: 1 }],
        needsApiKey: false,
        harness: "openai",
      },
    ],
    customAgents: [{ id: "ca", name: "Custom", command: "/bin/agent", args: ["--x"], envNames: ["KEY"] }],
    sidebarSections: [{ name: "Work", agentKeys: ["alpha", "beta"] }],
    routineFlows: [{ routineKey: "r1", fromAgentKey: "alpha", toAgentKey: "beta", instruction: "Pass it on." }],
    cleared: ["mcpServers"],
    workflows: [{ id: "w" }],
    routineFlowPositions: [{ agentKey: "alpha", nodeKey: "r1", x: 1.5, y: -2 }],
    extra: true,
  }),
  shared: "shared",
  signedIn: ["claude", "codex"],
  channels: [
    channel("team", {
      members: ["alpha", "beta", "alpha", "ghost"],
      lead: "beta",
      isolated: true,
      browser: { on: true },
      icon: "star",
      image: "channels/team/image.png",
      memories: ["Be brief."],
      routines: [routine("c1")],
      webhookRoutines: [{}],
      messages: ["channels/team/messages/1.json"],
      files: [{ path: "x" }],
    }),
    channel("ghosts", { members: ["ghost"] }),
    channel("lead-gone", { members: ["alpha"], lead: "beta" }),
    channel("team"),
    channel("Bad"),
    channel("img", { image: "channels/other/image.png" }),
    channel("trav", { messages: ["channels/trav/../x"] }),
    "not a channel",
  ],
  exporter: "Ada",
  serverPreferences: { timezone: "UTC", nested: { a: 1 } },
  serverIdentity: { name: "Server", logo: null },
  sharedSkills: [{ slug: "s", name: "S", path: "library/s", files: ["SKILL.md"] }],
  memberPreferences: [{ accountId: "a", server: null, agents: [], pins: [] }],
});

const invalidAgents = [
  agent("alpha"),
  agent("alpha"),
  agent("Bad-Key"),
  agent("-x"),
  agent("x".repeat(65)),
  agent("gamma", { name: "" }),
  agent("gamma", { name: "n".repeat(81) }),
  agent("gamma", { name: emoji.repeat(40) }),
  agent("delta", { name: emoji.repeat(41) }),
  agent("gamma", { avatarHue: 31 }),
  agent("gamma", { provider: "nope" }),
  agent("gamma", { reasoningEffort: "huge" }),
  agent("gamma", { busyMessageMode: "drop" }),
  agent("gamma", { taskLimit: 5 }),
  agent("gamma", { taskLimit: 1.5 }),
  agent("gamma", { avatar: "agents/other/a.png" }),
  agent("gamma", { files: "agents/gamma/../../x" }),
  agent("gamma", { skills: ["agents/gamma//x"] }),
  agent("gamma", { history: "/abs" }),
  agent("gamma", { skills: Array.from({ length: 33 }, (_, i) => `agents/gamma/s${i}`) }),
  agent("gamma", { memories: [{ text: "" }] }),
  agent("gamma", { memories: [{ text: "a", inclusion: "always" }] }),
  agent("gamma", { routines: [routine("r", { schedule: { kind: "daily", time: "25:00" } })] }),
  agent("gamma", { routines: [routine("r", { limitPolicy: "never" })] }),
  agent("gamma", { routines: [routine("r", { runs: Array.from({ length: 101 }, () => 0) })] }),
  agent("gamma", { notifications: "yes" }),
  agent("gamma", { title: undefined }),
  agent("epsilon", { avatarColor: 1 }),
  agent("zeta", { preferences: null, webhookRoutines: [] }),
  null,
  [],
  "agent",
];

const cases: [string, unknown][] = [
  ["minimal", file()],
  ["full", full],
  ["invalid agents", file({ agents: invalidAgents })],
  ["settings invalid", file({ settings: settings({ mcpServers: [mcp({ transport: "ws" })] }) })],
  ["settings invalid only", file({ agents: [], settings: { mcpServers: [] } })],
  ["settings only", file({ agents: [], settings: settings() })],
  ["server preferences only", file({ agents: [], serverPreferences: {} })],
  ["empty", file({ agents: [] })],
  ["all agents invalid", file({ agents: [agent("Bad")] })],
  ["newer", file({ version: 2 })],
  ["version float", file({ version: 1.0 })],
  ["version string", file({ version: "1" })],
  ["wrong format", file({ format: "codebot-agent-import" })],
  ["missing signedIn", file({ signedIn: undefined })],
  ["bad signedIn", file({ signedIn: ["nope"] })],
  ["shared other", file({ shared: "other" })],
  ["exportedAt null", file({ source: { appVersion: "", exportedAt: null } })],
  ["exportedAt bad", file({ source: { appVersion: "9", exportedAt: "not a date" } })],
  ["exportedAt empty", file({ source: { appVersion: "9", exportedAt: "" } })],
  ["exportedAt plain", file({ source: { appVersion: "9", exportedAt: "2026-03-01" } })],
  ["appVersion long", file({ source: { appVersion: "v".repeat(65), exportedAt: null } })],
  ["exporter long", file({ exporter: "e".repeat(129) })],
  ["serverPreferences array", file({ serverPreferences: [] })],
  ["serverPreferences null", file({ serverPreferences: null })],
  ["too many agents", file({ agents: Array.from({ length: 101 }, (_, i) => agent(`a${i}`)) })],
  ["channels not array", file({ channels: {} })],
  ["array", []],
  ["null", null],
];

const encoder = new TextEncoder();
const raw: [string, Uint8Array][] = [
  ...cases.map(([name, value]): [string, Uint8Array] => [name, encoder.encode(JSON.stringify(value))]),
  ["not json", encoder.encode("{")],
  ["bad utf-8", new Uint8Array([0x7b, 0xff, 0x7d])],
  ["bom", encoder.encode(`\u{feff}${JSON.stringify(file())}`)],
  ["two boms", encoder.encode(`\u{feff}\u{feff}${JSON.stringify(file())}`)],
  [
    "duplicate keys",
    encoder.encode(
      '{"format":"x","format":"codebot-instance-transfer","version":1,"source":{"appVersion":"1","exportedAt":null},"agents":[],"settings":null,"shared":null,"signedIn":[],"serverPreferences":{}}',
    ),
  ],
  ["whitespace", encoder.encode(`\n\t ${JSON.stringify(file())} \r\n`)],
];

const manifests = raw.map(([name, bytes]) => {
  try {
    const { manifest, warnings } = decodeTransferManifest(bytes);
    return { name, bytes: Buffer.from(bytes).toString("base64"), manifest, warnings };
  } catch (error) {
    return { name, bytes: Buffer.from(bytes).toString("base64"), error: (error as Error).message };
  }
});

writeFileSync(join(out, "transfer-manifests.json"), `${JSON.stringify(manifests, null, 2)}\n`);
console.log(`transfer-manifests.json: ${manifests.length} cases`);

const workflow = (kind: string, fields: Record<string, unknown>) => ({
  id: kind,
  graph: { nodes: [{ kind, fields }] },
});
const copyInputs: [string, unknown][] = [
  ["full", full],
  ["no settings", file()],
  ["settings not object", file({ settings: [1] })],
  [
    "workflows",
    file({
      sharedSkills: [],
      settings: {
        ...settings({ mcpServers: [mcp()], routineFlows: "x" }),
        workflows: [
          workflow("agent", { agentId: "alpha" }),
          workflow("agent", { agentId: "ghost" }),
          workflow("output", { channelId: "team" }),
          workflow("output", { channelId: "alpha" }),
          { graph: { nodes: "x" } },
          null,
        ],
        routineFlowPositions: [{ x: 1 }],
      },
      channels: [{ key: "team" }, { key: 3 }],
    }),
  ],
  ["no kept workflow", file({ settings: { workflows: [workflow("agent", { agentId: "zzz" })] } })],
  ["numbers", { "2": 1, b: 1.0, a: 1e21, c: 1.5e-7, d: -0, e: 123456789012345680000, "1": [0.1, 2e-6] }],
  ["unicode", { text: `${emoji} \u2028 \u0001 "q" / \\`, sharedSkills: 1 }],
  ["array", [1]],
  ["string", "x"],
];
const copies = copyInputs.map(([name, value]) => {
  const bytes = encoder.encode(JSON.stringify(value));
  const copied = copyManifestBytes(bytes);
  return {
    name,
    bytes: Buffer.from(bytes).toString("base64"),
    copy: copied === null ? null : new TextDecoder().decode(copied),
  };
});
writeFileSync(join(out, "transfer-copy-manifests.json"), `${JSON.stringify(copies, null, 2)}\n`);
console.log(`transfer-copy-manifests.json: ${copies.length} cases`);

const manifestBytes = encoder.encode(JSON.stringify(full));
const store = { level: 0 } as const;
const zips: [string, Uint8Array][] = [
  [
    "transfer",
    zipSync({
      "agents/alpha/files/notes.md": encoder.encode("# Notes\n".repeat(50)),
      "codebot-transfer.json": [manifestBytes, store],
      "library/skill/SKILL.md": encoder.encode("skill"),
      "LIBRARY/upper.md": encoder.encode("upper"),
      "agents/alpha/avatar.png": [new Uint8Array([137, 80, 78, 71]), store],
      "shared/x.txt": encoder.encode("shared"),
    }),
  ],
  ["deflated manifest", zipSync({ "codebot-transfer.json": [manifestBytes, { level: 6 }] })],
  ["no manifest", zipSync({ "a.txt": encoder.encode("a") })],
  ["not a zip", encoder.encode("hello")],
  ["empty", new Uint8Array()],
];
const broken = zipSync({ "codebot-transfer.json": [manifestBytes, store] });
broken[60] = (broken[60] ?? 0) ^ 0xff;
const renamed = zipSync({ "codebot-transfer.json": [manifestBytes, store] });
renamed[40] = (renamed[40] ?? 0) ^ 0xff;
zips.push(["local name changed", renamed]);
zips.push(["bad crc", broken]);
const comment = zipSync({ "codebot-transfer.json": [encoder.encode(JSON.stringify(file())), store] });
const withComment = new Uint8Array(comment.length + 5);
withComment.set(comment);
withComment.set(encoder.encode("hello"), comment.length);
withComment[comment.length - 2] = 5;
zips.push(["comment", withComment]);
const transfers = zips.map(([name, zip]) => {
  const result = copyTransfer({ size: zip.length, read: (offset, length) => zip.subarray(offset, offset + length) });
  return {
    name,
    zip: Buffer.from(zip).toString("base64"),
    copy: result && { offset: result.offset, tail: Buffer.from(result.tail).toString("base64") },
  };
});
writeFileSync(join(out, "transfer-copies.json"), `${JSON.stringify(transfers, null, 2)}\n`);
console.log(`transfer-copies.json: ${transfers.length} cases`);

const long = "x".repeat(129);
const ids = Array.from({ length: 101 }, (_, i) => `a${i}`);
const inputValues: unknown[] = [
  null,
  [],
  "x",
  1,
  {},
  { agentIds: ["a"], includeFiles: true, includeSettings: false },
  { agentIds: ["a", "b"], includeFiles: false, includeSettings: true, includeHistory: true, extra: 1 },
  { agentIds: ["a"], includeFiles: true, includeSettings: true, includeHistory: false, includeChannelMessages: false },
  {
    agentIds: ["a"],
    includeFiles: true,
    includeSettings: true,
    includeChannelMessages: true,
    includeServerPreferences: true,
  },
  { agentIds: ["a"], includeFiles: true, includeSettings: true, includeServerPreferences: false },
  { agentIds: ["a"], includeFiles: true, includeSettings: true, includeHistory: null },
  { agentIds: ["a"], includeFiles: true, includeSettings: true, includeServerPreferences: 1 },
  { agentIds: ["a"], includeFiles: 1, includeSettings: true },
  { agentIds: ["a"], includeFiles: true },
  { agentIds: [], includeFiles: true, includeSettings: true },
  { agentIds: ["a", "a"], includeFiles: true, includeSettings: true },
  { agentIds: [""], includeFiles: true, includeSettings: true },
  { agentIds: [long], includeFiles: true, includeSettings: true },
  { agentIds: [emoji.repeat(64)], includeFiles: true, includeSettings: true },
  { agentIds: [emoji.repeat(65)], includeFiles: true, includeSettings: true },
  { agentIds: ids, includeFiles: true, includeSettings: true },
  { agentIds: ids.slice(0, 100), includeFiles: true, includeSettings: true },
  { agentIds: "a", includeFiles: true, includeSettings: true },
  { token: "t1", keys: ["alpha"], includeSettings: false },
  { token: "t1", keys: [], includeSettings: true, extra: 1 },
  { token: "t1", keys: [], includeSettings: false },
  { token: "t1", keys: [], includeSettings: false, includeServerPreferences: true },
  { token: "t1", keys: [], includeSettings: false, includeServerPreferences: false },
  { token: "t1", keys: ["alpha"], includeSettings: true, includeServerPreferences: "yes" },
  { token: "t1", keys: ["Alpha"], includeSettings: true },
  { token: "t1", keys: ["alpha", "alpha"], includeSettings: true },
  { token: "t1", keys: ["alpha"], includeSettings: 0 },
  { token: "", keys: ["alpha"], includeSettings: true },
  { token: long, keys: ["alpha"], includeSettings: true },
  { token: 5, keys: ["alpha"], includeSettings: true },
  { token: "t1", keys: ["x".repeat(65)], includeSettings: true },
  { fromServerId: "local", agentIds: ["a"] },
  { fromServerId: "", agentIds: ["a"] },
  { fromServerId: "s", agentIds: [] },
  { fromServerId: "s", agentIds: ["a", "a"], extra: true },
  { fromServerId: long, agentIds: ["a"] },
];
const tokenValues: unknown[] = [
  "t",
  "",
  "   ",
  "\u{feff}",
  "\u00a0x",
  long,
  "y".repeat(128),
  emoji.repeat(64),
  emoji.repeat(65),
  1,
  null,
  {},
];
const outcome = (parse: (value: unknown) => unknown, value: unknown) => {
  try {
    return { value: parse(value) };
  } catch (error) {
    return { error: (error as Error).message };
  }
};
const parsers = {
  export: parseExportInstanceInput,
  apply: parseApplyInstanceTransferInput,
  copy: parseCopyInstanceAgentsInput,
};
const inputs = {
  values: inputValues,
  results: Object.fromEntries(
    Object.entries(parsers).map(([name, parse]) => [name, inputValues.map((value) => outcome(parse, value))]),
  ),
  tokens: tokenValues,
  tokenResults: tokenValues.map((value) => outcome(stringPayload("token"), value)),
};
writeFileSync(join(out, "transfer-inputs.json"), `${JSON.stringify(inputs, null, 2)}\n`);
console.log(`transfer-inputs.json: ${inputValues.length} values x 3, ${tokenValues.length} tokens`);

// `writeZipEffect` without the file: the same fflate calls, at a fixed time in UTC.
process.env.TZ = "UTC";
const zipTimes = [Date.UTC(2026, 2, 1, 10, 7, 59, 500), Date.UTC(1980, 0, 1), Date.UTC(2099, 11, 31, 23, 59, 59)];
const zipEntries: { name: string; data: string; executable?: boolean }[][] = [
  [],
  [{ name: "codebot-transfer.json", data: Buffer.from(JSON.stringify(full, null, 2)).toString("base64") }],
  [
    { name: "codebot-transfer.json", data: Buffer.from("{}").toString("base64") },
    {
      name: "agents/alpha/files/run.sh",
      data: Buffer.from("#!/bin/sh\necho hi\n").toString("base64"),
      executable: true,
    },
    { name: "agents/alpha/files/notes.md", data: Buffer.from("notes").toString("base64"), executable: false },
    { name: `agents/alpha/files/caf\u00e9 ${emoji}.txt`, data: "", executable: false },
    {
      name: "agents/alpha/avatar.png",
      data: Buffer.from(new Uint8Array(3_000).map((_, i) => i * 7)).toString("base64"),
    },
  ],
];
const realNow = Date.now;
const writtenZips = zipTimes.flatMap((time) =>
  zipEntries.map((entries) => {
    Date.now = () => time;
    const chunks: Uint8Array[] = [];
    const zip = new Zip((failure, chunk) => {
      if (failure) throw failure;
      chunks.push(chunk);
    });
    for (const entry of entries) {
      const file = new ZipPassThrough(entry.name);
      if (entry.executable !== undefined) {
        file.os = 3;
        file.attrs = (entry.executable ? 0o100755 : 0o100644) * 0x10000;
      }
      zip.add(file);
      file.push(new Uint8Array(Buffer.from(entry.data, "base64")), true);
    }
    zip.end();
    Date.now = realNow;
    return { time, entries, zip: Buffer.concat(chunks).toString("base64") };
  }),
);
writeFileSync(join(out, "transfer-zips.json"), `${JSON.stringify(writtenZips, null, 2)}\n`);
console.log(`transfer-zips.json: ${writtenZips.length} zips`);

// `createRedaction`: each call in order on one redaction, then `cleared()`.
const redactionCalls: [string, string, string | string[]][] = [
  ["url", "a", ""],
  ["url", "a", "https://example.com/v1"],
  ["url", "b", "https://user:pw@example.com/v1?key=1#top"],
  ["url", "c", "https://example.com/v1?"],
  ["url", "c", "https://example.com/v1#"],
  ["url", "d", "not a url"],
  ["url", "d", "HTTPS://Example.COM:443/a/../b?x"],
  ["url", "e", "file:///tmp/a?x"],
  ["url", "e", "mailto:me@example.com?subject=x"],
  ["url", "e", "http://[::1]:8080/?q"],
  ["url", "e", "http://b\u00fccher.de/?q"],
  ["origin", "f", ""],
  ["origin", "f", "https://example.com"],
  ["origin", "f", "https://example.com/"],
  ["origin", "g", "https://example.com/mcp"],
  ["origin", "g", "https://example.com:8443/?token=1"],
  ["origin", "h", "custom:thing"],
  ["origin", "h", "nope"],
  ["origin", "h", "http://localhost:80/"],
  ["args", "i", ["--token", "abc", "--port", "8080", "API_KEY=1", "x:y", "--auth=1", "-k", "v", "--Secret", "-x"]],
  [
    "args",
    "j",
    ["--url=https://u:p@h/x?q", "https://h/?a", "=x", "MY_PASSWORD:", "plain", "--access-key", "--private_key", "z"],
  ],
  ["args", "k", ["Bearer", "--header", "X", "--apikey", "s\u017fecret", "--ſecret", "1", "--name:token", "q"]],
  ["args", "l", []],
];
const redaction = createRedaction();
const redactions = {
  calls: redactionCalls.map(([kind, owner, value]) => {
    const result =
      kind === "args"
        ? redaction.args(owner, value as string[])
        : kind === "url"
          ? redaction.url(owner, value as string)
          : redaction.origin(owner, value as string);
    return { kind, owner, value, result };
  }),
  cleared: redaction.cleared(),
};
writeFileSync(join(out, "transfer-redaction.json"), `${JSON.stringify(redactions, null, 2)}\n`);
console.log(`transfer-redaction.json: ${redactionCalls.length} calls`);

// `decodeRuns` (agent and channel) in UTC and in UTC+5 (`Etc/GMT-5`), and `transferRuns`.
const run = (extra: Record<string, unknown> = {}) => ({
  id: "run-1",
  kind: "scheduled",
  scheduledFor: "2026-03-01T09:30:00.000Z",
  routineName: "Daily",
  instruction: "Check.",
  status: "succeeded",
  error: null,
  createdAt: "2026-03-01T09:30:01.000Z",
  updatedAt: "2026-03-01T09:31:00.000Z",
  ...extra,
});
const runValues: unknown[] = [
  run(),
  run({ id: "r2", kind: "manual", source: "webhook", status: "running", extra: 1 }),
  run({ status: "queued" }),
  run({ status: "needs-attention" }),
  run({ status: "interrupted" }),
  run({ status: "bogus" }),
  run({ source: "chat" }),
  run({ source: null }),
  run({ kind: "other" }),
  run({ id: "" }),
  run({ id: "i".repeat(129) }),
  run({ routineName: "n".repeat(81) }),
  run({ instruction: "" }),
  run({ error: "" }),
  run({ error: "e".repeat(4100) }),
  run({ error: `${"e".repeat(3999)}${emoji}` }),
  run({ error: 5 }),
  run({ scheduledFor: "2026-03-01" }),
  run({ scheduledFor: "2026-03-01T09:30" }),
  run({ scheduledFor: "March 1, 2026 10:00" }),
  run({ scheduledFor: "Sun, 01 Mar 2026 09:30:00 GMT" }),
  run({ scheduledFor: "not a date" }),
  run({ scheduledFor: `2026-03-01T09:30:00.000Z${" ".repeat(40)}` }),
  run({ createdAt: "+275760-09-13T00:00:00.000Z" }),
  run({ createdAt: "+275760-09-13T00:00:00.001Z" }),
  run({ updatedAt: 5 }),
  run({ missed: { count: 2, until: null } }),
  run({ missed: { count: 2, until: "2026-03-02T00:00:00Z" } }),
  run({ missed: { count: 0, until: null } }),
  run({ missed: { count: 1.5, until: null } }),
  run({ missed: { count: 2 } }),
  run({ missed: { count: 2, until: "x" } }),
  run({ missed: null }),
  null,
  "run",
];
const decodedRuns = ["UTC", "Etc/GMT-5"].map((zone) => {
  process.env.TZ = zone;
  return { zone, agent: decodeRuns(runValues, false), channel: decodeRuns(runValues, true) };
});
process.env.TZ = "UTC";
const longRuns = Array.from({ length: 105 }, (_, i) => run({ id: `r${i}` }));
const transferInput = [
  run({ source: "test", missed: { count: 1, until: null }, other: true }),
  run({ source: undefined, missed: undefined }),
  run({ source: "", missed: null }),
];
const runsFixture = {
  values: runValues,
  decoded: decodedRuns,
  long: decodeRuns(longRuns, false).length,
  transfer: { input: transferInput, output: transferRuns(transferInput as never) },
};
// A cut inside a surrogate pair keeps the lone half in JavaScript; a Rust string cannot hold it, so the Rust port
// leaves the whole character out (`js_slice_to`). The fixture is written the same way.
const withoutLoneSurrogates = (_key: string, value: unknown) =>
  typeof value === "string" ? value.replace(/[\ud800-\udbff](?![\udc00-\udfff])/g, "") : value;
writeFileSync(join(out, "transfer-runs.json"), `${JSON.stringify(runsFixture, withoutLoneSurrogates, 2)}\n`);
console.log(`transfer-runs.json: ${runValues.length} runs x 2 zones`);

// `readPreferences` and `applyPreferences` with a fake port and agent service that record their calls. A port
// state: the answers of the reads, and the calls that fail (an Error, an Error with a cause, or a plain value).
interface PortState {
  level?: string | null;
  pinned?: boolean;
  autoApproves?: boolean;
  apiKeyNames?: string[] | "fail";
  fail?: Record<string, "error" | "cause" | "plain">;
}
const failWith = (kind: "error" | "cause" | "plain") =>
  kind === "plain"
    ? Effect.fail("nope")
    : Effect.fail(
        kind === "cause"
          ? new Error("outer", { cause: new Error(`inner ${"x".repeat(600)}`) })
          : new Error("It broke."),
      );
const fakes = (state: PortState, calls: unknown[]) => {
  const call = (name: string, ...args: unknown[]) => {
    calls.push([name, ...args]);
    const kind = state.fail?.[name];
    return kind ? failWith(kind) : Effect.succeed({});
  };
  return {
    port: {
      notificationLevel: () => state.level ?? null,
      setNotificationLevel: (agentId: string, level: string) => call("setNotificationLevel", agentId, level),
      pinned: () => state.pinned === true,
      pin: (agentId: string) => call("pin", agentId),
      autoApproves: () => state.autoApproves === true,
      setAutoApprove: (agentId: string, value: boolean) => call("setAutoApprove", agentId, value),
      apiKeyNames: () =>
        state.apiKeyNames === "fail" ? Effect.fail(new Error("no keys")) : Effect.succeed(state.apiKeyNames ?? []),
    },
    agents: {
      updateAgent: (input: unknown) => call("updateAgent", input),
      setAgentHidden: (input: unknown) => call("setAgentHidden", input),
    },
  };
};
const summary = (extra: Record<string, unknown> = {}) => ({ id: "agent-1", name: "Ada", ...extra });
const readCases: [Record<string, unknown>, PortState][] = [
  [summary(), {}],
  [
    summary({
      access: "workspace",
      computerUse: false,
      allowAutomation: true,
      allowNewChat: false,
      quickAcknowledgement: true,
      memory: false,
      fastMode: true,
      ultrafast: true,
      backupModels: { automatic: true, order: [] },
      hiddenAt: "2026-01-01T00:00:00.000Z",
      additionalFolders: ["/a", "/b"],
    }),
    { level: "needs-me", pinned: true, autoApproves: true, apiKeyNames: Array.from({ length: 70 }, (_, i) => `K${i}`) },
  ],
  [
    summary({ access: "", memory: true, ultrafast: false, hiddenAt: null, additionalFolders: [], computerUse: null }),
    { level: "", apiKeyNames: "fail" },
  ],
];
const applyValues: [unknown, PortState, boolean, boolean][] = [
  [null, {}, true, true],
  [{}, {}, true, true],
  [
    {
      computerUse: false,
      quickAcknowledgement: false,
      memory: false,
      fastMode: true,
      ultrafast: true,
      allowAutomation: false,
      allowNewChat: false,
      backupModels: { automatic: false, order: [] },
      access: "workspace",
      hidden: true,
      notificationLevel: "all",
      pinned: true,
      autoApprove: false,
      apiKeyNames: ["A", 1, "B"],
      folderCount: 3,
    },
    { autoApproves: true },
    true,
    true,
  ],
  [
    {
      computerUse: true,
      fastMode: false,
      ultrafast: true,
      allowAutomation: true,
      allowNewChat: true,
      backupModels: { order: [] },
      access: "full",
      autoApprove: true,
      folderCount: 1.5,
    },
    {},
    true,
    true,
  ],
  [{ notificationLevel: "loud", pinned: true, autoApprove: true }, { autoApproves: true }, false, true],
  [{ notificationLevel: "nothing", pinned: true, autoApprove: false }, { autoApproves: true }, true, false],
  [
    { memory: false, access: "workspace", hidden: true, notificationLevel: "all", pinned: true, autoApprove: false },
    {
      autoApproves: true,
      fail: {
        updateAgent: "error",
        setAgentHidden: "cause",
        setNotificationLevel: "plain",
        pin: "error",
        setAutoApprove: "cause",
      },
    },
    true,
    true,
  ],
  [{ apiKeyNames: Array.from({ length: 70 }, (_, i) => `K${i}`), folderCount: 0 }, {}, true, true],
  [{ folderCount: 9007199254740992 }, {}, true, true],
  [[1], {}, true, true],
];
void (async () => {
  const reads = [];
  for (const [agent, state] of readCases) {
    const { port } = fakes(state, []);
    reads.push({ agent, state, preferences: await Effect.runPromise(readPreferences(agent as never, port as never)) });
  }
  const applies = [];
  for (const [value, state, owner, withPort] of applyValues) {
    const calls: unknown[] = [];
    const warnings: string[] = [];
    const { port, agents } = fakes(state, calls);
    await Effect.runPromise(
      applyPreferences(summary() as never, value, agents as never, withPort ? (port as never) : null, owner, warnings),
    );
    applies.push({ value, state, owner, withPort, calls, warnings });
  }
  const stopped = [
    null,
    {},
    { hidden: true },
    { hidden: true, hiddenWorks: true },
    { hidden: true, hiddenWorks: 1 },
    { hidden: 1 },
  ].map((value) => [value, hiddenAgentWasStopped(value)]);
  writeFileSync(join(out, "transfer-preferences.json"), `${JSON.stringify({ reads, applies, stopped }, null, 2)}\n`);
  console.log(`transfer-preferences.json: ${reads.length} reads, ${applies.length} applies`);
})();

// `isRoutineSchedule`.
const schedules: unknown[] = [
  null,
  [],
  {},
  { kind: 1 },
  { kind: "never" },
  { kind: "hourly", minute: 0 },
  { kind: "hourly", minute: 59 },
  { kind: "hourly", minute: 60 },
  { kind: "hourly", minute: 1.5 },
  { kind: "hourly", minute: "1" },
  { kind: "daily", time: "00:00" },
  { kind: "daily", time: "23:59" },
  { kind: "daily", time: "24:00" },
  { kind: "daily", time: "9:30" },
  { kind: "daily", time: "09:60" },
  { kind: "weekdays", time: "19:05" },
  { kind: "daily", time: "09:30\n" },
  { kind: "weekly", weekday: 6, time: "10:00" },
  { kind: "weekly", weekday: 7, time: "10:00" },
  { kind: "monthly", day: 31, time: "10:00" },
  { kind: "monthly", day: 0, time: "10:00" },
  { kind: "interval", amount: 3, unit: "minutes", anchorAt: "2026-01-01T00:00:00Z" },
  { kind: "interval", amount: 100001, unit: "days", anchorAt: "2026-01-01" },
  { kind: "interval", amount: 1, unit: "weeks", anchorAt: "2026-01-01" },
  { kind: "interval", amount: 1, unit: "days", anchorAt: "soon" },
  { kind: "interval", amount: 1, unit: "hours", anchorAt: "Jan 1 2026" },
  { kind: "advanced", months: [1, 12], days: { kind: "every-day" }, time: { kind: "at-time", time: "08:00" } },
  { kind: "advanced", months: [], days: { kind: "every-day" }, time: { kind: "at-time", time: "08:00" } },
  { kind: "advanced", months: [13], days: { kind: "every-day" }, time: { kind: "at-time", time: "08:00" } },
  {
    kind: "advanced",
    months: [2],
    days: { kind: "days-of-week", days: [0, 6] },
    time: { kind: "every", amount: 5, unit: "minutes" },
  },
  {
    kind: "advanced",
    months: [2],
    days: { kind: "days-of-week", days: [] },
    time: { kind: "every", amount: 5, unit: "minutes" },
  },
  {
    kind: "advanced",
    months: [2],
    days: { kind: "days-of-month", days: [31] },
    time: { kind: "every", amount: 5, unit: "days" },
  },
  {
    kind: "advanced",
    months: [2],
    days: { kind: "days-of-month", days: [32] },
    time: { kind: "at-time", time: "08:00" },
  },
  { kind: "advanced", months: [2], days: { kind: "weird", days: [1] }, time: { kind: "at-time", time: "08:00" } },
  { kind: "custom", expression: "* * * * *" },
  { kind: "custom", expression: "" },
  { kind: "custom", expression: "x".repeat(256) },
  { kind: "custom", expression: emoji.repeat(127) },
  { kind: "custom", expression: emoji.repeat(128) },
  { kind: "once", date: "2028-02-29", time: "10:00" },
  { kind: "once", date: "2027-02-29", time: "10:00" },
  { kind: "once", date: "2026-13-01", time: "10:00" },
  { kind: "once", date: "0000-01-01", time: "10:00" },
  { kind: "once", date: "2026-1-01", time: "10:00" },
  { kind: "once", date: "2026-04-31", time: "10:00" },
];
writeFileSync(
  join(out, "transfer-schedules.json"),
  `${JSON.stringify(
    schedules.map((value) => [value, isRoutineSchedule(value)]),
    null,
    2,
  )}\n`,
);
console.log(`transfer-schedules.json: ${schedules.length} schedules`);
