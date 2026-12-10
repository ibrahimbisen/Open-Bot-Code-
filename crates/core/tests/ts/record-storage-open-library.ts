// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records the TS behavior of `storage:open-file` (the real `openAttachmentForServer`, electron stubbed), and of
// `storage:get-library-folders` / `storage:change-library-folders` (`parseLibraryFolderAction`,
// `decodeLibraryFoldersSnapshot`) for the Rust parity test of `crates/core/src/channels/storage/library_channels.rs`
// (STORAGE-2). Everything happens in a temp folder under $OBC/data/storage-2.
// Run from the repo root:  $OBC/tools/heavy.sh bun crates/core/tests/ts/record-storage-open-library.ts
import { mock } from "bun:test";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const base = process.env.OBC ? `${process.env.OBC}/data/storage-2` : "/tmp";
mkdirSync(base, { recursive: true });
const root = mkdtempSync(join(base, "record-open-"));
const downloads = join(root, "Downloads");
mkdirSync(downloads);
const calls: unknown[] = [];
const saveAnswer = { path: "" };
mock.module("electron", () => ({
  app: { getPath: (name: string) => (name === "downloads" ? downloads : root) },
  dialog: {
    showSaveDialog: async (...args: unknown[]) => {
      calls.push(["save", args.at(-1)]);
      return saveAnswer.path ? { canceled: false, filePath: saveAnswer.path } : { canceled: true };
    },
    showOpenDialog: async () => ({ canceled: true, filePaths: [] }),
  },
  shell: {
    openPath: async (path: string) => {
      calls.push(["openPath", path.replace(root, "<root>")]);
      return "";
    },
    showItemInFolder: (path: string) => {
      calls.push(["reveal", path.replace(root, "<root>")]);
    },
  },
  BrowserWindow: class {},
  ipcMain: { handle() {}, on() {}, removeHandler() {} },
}));

const { openAttachmentForServer } = await import("../../../../src/main/ipc/attachment-handlers");
const { decodeLibraryFoldersSnapshot, parseLibraryFolderAction } = await import("@codebot/contracts/ipc");

const source = join(root, "a.txt");
writeFileSync(source, "hello");
const mailbox = { resolveAttachment: () => ({ resolve: () => null }) } as never;
void mailbox;

import { Effect } from "effect";

const deps = (name: string, path: string | null, remote?: { name: string; text: string }) =>
  ({
    getMainWindow: () => null,
    translate: (key: string) => key,
    mailbox: { resolveAttachment: () => Effect.succeed(path ? { name, path } : null) },
    remoteServers: {
      downloadAttachment: () =>
        Effect.succeed({ name: remote?.name ?? name, bytes: new TextEncoder().encode(remote?.text ?? "") }),
    },
  }) as never;
async function run(fn: () => Promise<unknown>) {
  try {
    await fn();
    return { ok: null };
  } catch (error) {
    return { error: (error as Error).message };
  }
}
function listing() {
  return Object.fromEntries(
    readdirSync(downloads)
      .sort()
      .map((f) => [f, readFileSync(join(downloads, f), "utf8")]),
  );
}

const open: unknown[] = [];
async function step(label: string, fn: () => Promise<unknown>) {
  calls.length = 0;
  const result = await run(fn);
  open.push({ label, ...(result as object), downloads: listing(), calls: [...calls] });
}
const local = (action: string, name = "a.txt", path: string | null = source) =>
  openAttachmentForServer(deps(name, path), "local", { attachmentId: "att1", action } as never);
await step("save", () => local("save"));
await step("save again", () => local("save"));
await step("save third", () => local("save"));
await step("save no extension", () => local("save", "notes"));
await step("save no extension again", () => local("save", "notes"));
await step("save unsafe name", () => local("save", "../we<ird>:name?.txt.  "));
await step("save empty name", () => local("save", ""));
await step("save unknown attachment", () => local("save", "x", null));
await step("open text", () => local("open"));
await step("open html", () => local("open", "page.html", join(root, "page.html")));
await step("open unknown type", () => local("open", "x.bin", join(root, "x.bin")));
await step("reveal", () => local("reveal"));
await step("download canceled", () => local("download"));
saveAnswer.path = join(root, "chosen.txt");
await step("download chosen", () => local("download"));
const remote = (action: string, name: string, text = "remote") =>
  openAttachmentForServer(deps("unused", null, { name, text }), "s1", { attachmentId: "att2", action } as never);
await step("remote save", () => remote("save", "r.txt"));
await step("remote save again", () => remote("save", "r.txt", "again"));
await step("remote save empty name", () => remote("save", ""));
saveAnswer.path = join(root, "remote-chosen.txt");
await step("remote download", () => remote("download", "r.txt"));

// ---- library folders -----------------------------------------------------------------------------------
function outcome(run: () => unknown) {
  try {
    return { ok: run() ?? null };
  } catch (error) {
    return { error: (error as Error).message };
  }
}
const folder = { id: "f1", agentId: "a1", name: "Docs" };
const actions: unknown[] = [
  { type: "create", id: "f1", agentId: "a1", name: "  Docs  " },
  { type: "create", id: "f2", agentId: "a1", name: "Sub", parentId: "f1", fileIds: ["x", "y"] },
  { type: "create", id: "f2", agentId: "a1", name: "Sub", extra: 1 },
  { type: "create", id: "", agentId: "a1", name: "Sub" },
  { type: "rename", folderId: "f1", name: "New" },
  { type: "delete", folderId: "f1" },
  { type: "move", folderId: "f1", parentId: null, beforeFolderId: "f2" },
  { type: "move", folderId: "f1", parentId: "f3", beforeFolderId: null },
  { type: "place", fileIds: ["x", "y"], folderId: null },
  { type: "place", fileIds: ["x", "x"], folderId: "f1" },
  {
    type: "restore",
    folders: [
      { index: 0, folder },
      { index: 2, folder: { ...folder, id: "f2", parentId: "f1" } },
    ],
    placement: { x: "f1" },
  },
  { type: "restore", folders: [{ index: -1, folder }], placement: {} },
  { type: "nope" },
  [],
  null,
];
const snapshots: unknown[] = [
  { revision: 0, folders: [], placement: {} },
  { revision: 3, folders: [folder, { id: "f2", agentId: "a1", name: "Sub", parentId: "f1" }], placement: { x: "f2" } },
  { revision: 3, folders: [folder], placement: { x: "gone" } },
  { revision: -1, folders: [], placement: {} },
  { revision: 1, folders: "no", placement: {} },
  { revision: 1, folders: [], placement: [] },
  [],
  null,
];
const library = {
  actions: actions.map((input) => ({ input, ...outcome(() => parseLibraryFolderAction(input)) })),
  snapshots: snapshots.map((input) => ({ input, ...outcome(() => decodeLibraryFoldersSnapshot(input)) })),
};

const target = `${process.cwd()}/crates/core/tests/fixtures/storage-open-library.json`;
const text = JSON.stringify({ open, library }, null, 2).replaceAll(root, "<root>");
writeFileSync(target, `${text}\n`);
console.log(`wrote ${target}`);
