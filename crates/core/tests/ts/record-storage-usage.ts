// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records the TS behavior of `storage:get-usage`, `storage:delete-file` and `storage:clear` for the Rust parity test
// of `crates/core/src/channels/storage/` (STORAGE): the input parsers and the real `StorageUsageScanner` and
// `StorageUsageService` over a temp tree, a made-up database and made-up mailbox, agents, channels and workflow files.
// Nothing outside the temp folder is read or removed.
// Run from the repo root:
//   $OBC/tools/heavy.sh bun crates/core/tests/ts/record-storage-usage.ts
import { mkdirSync, mkdtempSync, readdirSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { join, relative } from "node:path";
import {
  assertStorageUsageScope,
  decodeChannelStorageUsage,
  decodeStorageUsage,
  parseClearStorageInput,
  parseDeleteStoredFileInput,
  parseGetStorageUsageInput,
  parseOpenStoredFileInput,
} from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { runCauseEffect } from "../../../../src/backend/effect-boundary";
import { StorageUsageScanner, StorageUsageService } from "../../../../src/backend/storage-usage";

const out = process.env.OBC ? `${process.env.OBC}/data/storage` : "/tmp";
mkdirSync(out, { recursive: true });
const root = mkdtempSync(join(out, "record-usage-"));

function outcome(run: () => unknown): unknown {
  try {
    return { ok: run() ?? null };
  } catch (error) {
    return { error: (error as Error).message };
  }
}
async function settle(run: () => Promise<unknown>): Promise<unknown> {
  try {
    return { ok: (await run()) ?? null };
  } catch (error) {
    return { error: (error as Error).message };
  }
}

// ---- the tree: relative path -> size -------------------------------------------------------------------------
const tree: Record<string, number> = {
  "ws/a1/notes.txt": 100,
  "ws/a1/src/main.rs": 250,
  "ws/a2/readme.md": 40,
  "data/codebot.db": 1000,
  "data/codebot.db-wal": 30,
  "data/remote-attachments/x.bin": 11,
  "data/remote-attachments/sub/y.bin": 22,
  "data/remote-shared-files/z.txt": 5,
  "data/logs/main/app.log": 7,
  "data/logs/main/app.log.1": 8,
  "data/logs/main/app.log.x": 9,
  "data/logs/main/keep.txt": 13,
  "data/logs/agents/a.log": 3,
  "downloads/d1.bin": 64,
  "runtimes/r1/bin": 128,
  "files/att1.png": 500,
  "files/att2.txt": 20,
  "files/gen1.png": 300,
  "files/gen2.txt": 70,
};
for (const [path, size] of Object.entries(tree)) {
  const full = join(root, path);
  mkdirSync(join(full, ".."), { recursive: true });
  writeFileSync(full, Buffer.alloc(size, 1));
  utimesSync(full, 1_700_000_000, 1_700_000_000);
}

const attachment = (id: string, name: string, size: number, kind = "file") => ({
  id,
  name,
  size,
  kind,
  mimeType: kind === "image" ? "image/png" : "text/plain",
  previewKind: kind === "image" ? "image" : "none",
  previewUrl: null,
});
let stored: any[] = [
  {
    attachment: attachment("att1", "att1.png", 500, "image"),
    path: join(root, "files/att1.png"),
    source: "attachment",
    messageId: "a1",
    agentId: "ag1",
    createdAt: "2026-01-01T00:00:00.000Z",
  },
  {
    attachment: attachment("att2", "att2.txt", 20),
    path: join(root, "files/att2.txt"),
    source: "attachment",
    messageId: "b1",
    agentId: "ag2",
    createdAt: "2026-01-02T00:00:00.000Z",
  },
  {
    attachment: attachment("gen1", "gen1.png", 300, "image"),
    path: join(root, "files/gen1.png"),
    source: "generated",
    messageId: null,
    createdAt: "2026-01-03T00:00:00.000Z",
  },
  {
    attachment: attachment("gen2", "gen2.txt", 70),
    path: join(root, "files/gen2.txt"),
    source: "generated",
    messageId: null,
    createdAt: "2026-01-04T00:00:00.000Z",
  },
  {
    attachment: attachment("gone", "gone.txt", 5),
    path: join(root, "files/gone.txt"),
    source: "attachment",
    messageId: "c1",
    agentId: "ag1",
    createdAt: "2026-01-05T00:00:00.000Z",
  },
];
const agents = [
  { id: "ag1", workspacePath: join(root, "ws/a1") },
  { id: "ag2", workspacePath: join(root, "ws/a2") },
];
const threads = [
  { thread_id: "th1", agent_id: "ag1", title: "First" },
  { thread_id: "th2", agent_id: "ag2", title: "Second" },
];
const placements = [
  { attachment_id: "th1:a1:att1", owner_id: "th1:a1", created_at: "2026-01-01T00:00:10.000Z" },
  { attachment_id: "th1:c1:gone", owner_id: "th1:c1", created_at: "2026-01-01T00:00:20.000Z" },
  { attachment_id: "th2:b1:att1", owner_id: "th2:b1", created_at: "2026-01-02T00:00:10.000Z" },
  { attachment_id: "th2:b1:att2", owner_id: "th2:b1", created_at: "2026-01-02T00:00:11.000Z" },
];
const sizes: Record<string, { message_count: number; bytes: number }> = {
  th1: { message_count: 4, bytes: 400 },
  th2: { message_count: 1, bytes: 90 },
};
const database = {
  prepare(sql: string) {
    if (sql.includes("FROM projection_threads"))
      return {
        all: (agentId?: string) => (agentId === undefined ? threads : threads.filter((t) => t.agent_id === agentId)),
      };
    if (sql.includes("projection_thread_messages"))
      return { get: (threadId: string) => ({ ...(sizes[threadId] ?? { message_count: 0, bytes: 0 }) }) };
    if (sql.includes("projection_attachments"))
      return {
        all: (afterId: string, limit: number) =>
          placements
            .filter((p) => p.attachment_id > afterId)
            .sort((a, b) => (a.attachment_id < b.attachment_id ? -1 : 1))
            .slice(0, limit),
      };
    throw new Error(`unexpected query ${sql}`);
  },
} as any;

const sources: any = {
  roots: {
    database: join(root, "data/codebot.db"),
    downloads: join(root, "downloads"),
    caches: ["remote-attachments", "remote-shared-files", "remote-workspace-files"].map((n) => join(root, "data", n)),
    logs: ["remote", "update", "providers", "agents", "main"].map((n) => join(root, "data/logs", n)),
    runtimes: join(root, "runtimes"),
    data: join(root, "data"),
  },
  database: () => database,
  mailbox: {
    listStoredFiles: () => stored,
    deleteStoredFile: (id: string) =>
      Effect.sync(() => {
        stored = stored.filter((file) => file.attachment.id !== id);
      }),
  },
  agents: () => agents,
  channelFiles: (channelId: string) =>
    channelId === "ch1"
      ? [
          { attachmentId: "att2", messageId: "m9" },
          { attachmentId: "gen2", messageId: "m10" },
        ]
      : null,
  workflowFiles: () =>
    new Map([
      [
        "gen1",
        {
          workflow: { id: "wf1", name: "Flow", folder: { id: "f1", name: "Folder" } },
          createdAt: "2026-02-01T00:00:00.000Z",
        },
      ],
    ]),
  libraryFiles: () => new Set(["gen2", "att2"]),
};
const initialStored = JSON.parse(JSON.stringify(stored));
const service = new StorageUsageService(new StorageUsageScanner(sources), sources);

function listing(): string[] {
  const names: string[] = [];
  const walk = (dir: string) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) walk(full);
      else names.push(relative(root, full));
    }
  };
  walk(root);
  return names.sort();
}
const mask = (value: unknown): unknown =>
  JSON.parse(
    JSON.stringify(value)
      .split(root)
      .join("$ROOT")
      .replace(/"scannedAt":"[^"]*"/g, '"scannedAt":"$NOW"')
      .replace(/"freeBytes":(null|\d+)/g, '"freeBytes":"$FREE"'),
  );

const parsers = {
  usage: [
    null,
    [],
    {},
    { scope: "nope" },
    { scope: "host" },
    { scope: "host", force: 1 },
    { scope: "host", force: true },
    { scope: "agent" },
    { scope: "agent", agentId: "ag1" },
    { scope: "agent", agentId: "" },
    { scope: "agent", agentId: null },
    { scope: "conversation" },
    { scope: "conversation", conversationId: "th1" },
    { scope: "channel" },
    { scope: "channel", channelId: "ch1" },
    { scope: "host", channelId: "ch1" },
    { scope: "channel", channelId: "x".repeat(129) },
    { scope: "host", agentId: "ag1", extra: 1 },
  ].map((input) => ({ input, ...(outcome(() => parseGetStorageUsageInput(input)) as object) })),
  delete: [null, {}, { fileId: "" }, { fileId: 4 }, { fileId: "f1" }, { fileId: "x".repeat(129) }].map((input) => ({
    input,
    ...(outcome(() => parseDeleteStoredFileInput(input)) as object),
  })),
  clear: [null, {}, { category: "logs" }, { category: "caches" }, { category: "downloads" }, { category: 1 }].map(
    (input) => ({
      input,
      ...(outcome(() => parseClearStorageInput(input)) as object),
    }),
  ),
  openFile: [
    null,
    {},
    { fileId: "a", action: "save" },
    { fileId: "a", action: "open" },
    { fileId: "a", action: "x" },
    { fileId: "", action: "open" },
  ].map((input) => ({
    input,
    ...(outcome(() => parseOpenStoredFileInput(input)) as object),
  })),
};

const steps: any[] = [];
async function usage(input: unknown) {
  const parsed = parseGetStorageUsageInput(input);
  steps.push({ call: "usage", input, ...((await settle(() => runCauseEffect(service.usage(parsed)))) as object) });
}
await usage({ scope: "host", force: true });
await usage({ scope: "host" });
await usage({ scope: "agent", agentId: "ag1", force: true });
await usage({ scope: "agent", agentId: "nobody", force: true });
await usage({ scope: "conversation", conversationId: "th2", force: true });
await usage({ scope: "channel", channelId: "ch1", force: true });
await usage({ scope: "channel", channelId: "nope", force: true });
const del = async (fileId: string) => {
  steps.push({
    call: "delete",
    input: { fileId },
    ...((await settle(() => runCauseEffect(service.deleteFile(fileId)))) as object),
    after: listing(),
  });
};
const clear = async (category: "caches" | "logs") => {
  steps.push({
    call: "clear",
    input: { category },
    ...((await settle(() => runCauseEffect(service.clear(category)))) as object),
    after: listing(),
  });
};
await del("nope");
await del("att2");
await usage({ scope: "host", force: true });
await clear("logs");
await clear("caches");
await usage({ scope: "host", force: true });

// the answers of other servers
const fileRow = {
  ...attachment("f", "f.txt", 1),
  source: "attachment",
  agentId: null,
  conversation: null,
  messageId: null,
  createdAt: "t",
  status: "available",
  deletable: true,
};
const base = {
  scope: "host",
  agentId: null,
  conversationId: null,
  scannedAt: "t",
  freeBytes: null,
  breakdown: [],
  agents: [],
  conversations: [],
  files: [fileRow],
  truncated: false,
};
const decoders = {
  usage: [
    null,
    base,
    { ...base, scope: "x" },
    { ...base, freeBytes: -1 },
    { ...base, files: [{ ...fileRow, status: "x" }] },
    { ...base, channelId: "c", extra: 1 },
    { ...base, truncated: "no" },
    { ...base, files: [{ ...fileRow, workflow: { id: "w", name: "n", folder: null } }] },
  ].map((input) => ({ input, ...(outcome(() => decodeStorageUsage(input)) as object) })),
  channel: [
    null,
    { channelId: "c", scannedAt: "t", truncated: false, files: [fileRow] },
    { channelId: "", scannedAt: "t", truncated: false, files: [] },
    { channelId: "c", scannedAt: "t", truncated: false, files: [{}] },
  ].map((input) => ({ input, ...(outcome(() => decodeChannelStorageUsage(input)) as object) })),
  scope: [
    [{ ...base }, { scope: "host" }],
    [{ ...base }, { scope: "agent", agentId: "a" }],
    [
      { ...base, scope: "agent", agentId: "a" },
      { scope: "agent", agentId: "a" },
    ],
    [
      { ...base, scope: "channel", channelId: "c" },
      { scope: "channel", channelId: "c" },
    ],
    [
      { ...base, scope: "channel", channelId: "c" },
      { scope: "channel", channelId: "d" },
    ],
  ].map(([result, input]: any) => ({
    result,
    input,
    ...(outcome(() => assertStorageUsageScope(result, input)) as object),
  })),
};

const fixture = {
  ...(mask({ tree, steps, stored: initialStored, agents, threads, sizes, placements }) as object),
  parsers,
  decoders,
};
rmSync(root, { recursive: true, force: true });
writeFileSync(new URL("../fixtures/storage-usage.json", import.meta.url), `${JSON.stringify(fixture, null, 1)}\n`);
console.log("recorded", steps.length, "steps");
