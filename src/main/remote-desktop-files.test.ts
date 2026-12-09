import { mkdir, mkdtemp, readdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { numberedName, RemoteDesktopFileReceiver, RemoteFileError, safeRelativeSegments } from "./remote-desktop-files";

describe("safeRelativeSegments", () => {
  it.each([
    "../x",
    "a/../b",
    "a\\..\\b",
    "/abs",
    "\\\\server\\share\\f",
    "C:\\f",
    "C:f",
    "a//b",
    "NUL",
    "com1.txt",
    "bad\u0000",
    "bad\u0007",
    "dot.",
    "space ",
    ".",
    "..",
    "x".repeat(201),
    "f.codebot-part",
    "f.codebot-part.json",
    `${"a/".repeat(25)}f`,
  ])("refuses %j", (name) => {
    expect(() => safeRelativeSegments(name)).toThrow(RemoteFileError);
  });

  it("accepts plain names and folders, and normalizes to NFC", () => {
    expect(safeRelativeSegments("photo (1).png")).toEqual(["photo (1).png"]);
    expect(safeRelativeSegments("Pics\\sub/a.txt")).toEqual(["Pics", "sub", "a.txt"]);
    expect(safeRelativeSegments("e\u0301.txt")).toEqual(["\u00e9.txt"]);
  });
});

describe("numberedName", () => {
  it("numbers before the extension", () => {
    expect(numberedName("a.txt", 0)).toBe("a.txt");
    expect(numberedName("a.txt", 2)).toBe("a (2).txt");
    expect(numberedName("folder", 1)).toBe("folder (1)");
    expect(numberedName(".env", 1)).toBe(".env (1)");
  });
});

describe("RemoteDesktopFileReceiver", () => {
  let base: string;
  let root: string;
  const make = (options: Partial<ConstructorParameters<typeof RemoteDesktopFileReceiver>[0]> = {}) =>
    new RemoteDesktopFileReceiver({ root: () => root, freeBytes: async () => null, ...options });
  const start = { conflict: "rename" as const };

  beforeEach(async () => {
    base = await mkdtemp(join(tmpdir(), "codebot-files-test-"));
    root = join(base, "Received");
  });
  afterEach(async () => {
    await rm(base, { recursive: true, force: true });
  });

  it("receives chunks in order and renames the part file at the end", async () => {
    const receiver = make();
    const started = await receiver.start("s", "m", { ...start, name: "a.txt", size: 6 });
    await receiver.append("s", started.uploadId, 0, Buffer.from("abc"));
    await receiver.append("s", started.uploadId, 3, Buffer.from("def"));
    expect(await readdir(root)).toContain("a.txt.codebot-part");
    const done = await receiver.finish("s", started.uploadId);
    expect(done).toEqual({ finalName: "a.txt", bytes: 6 });
    expect(await readdir(root)).toEqual(["a.txt"]);
    expect(await readFile(join(root, "a.txt"), "utf8")).toBe("abcdef");
  });

  it("answers a wrong offset with the true offset", async () => {
    const receiver = make();
    const { uploadId } = await receiver.start("s", "m", { ...start, name: "a.txt", size: 6 });
    await receiver.append("s", uploadId, 0, Buffer.from("abc"));
    await expect(receiver.append("s", uploadId, 0, Buffer.from("abc"))).rejects.toMatchObject({
      code: "offset_mismatch",
      status: 409,
      receivedBytes: 3,
    });
  });

  it("takes over a partial file of the same member after a restart", async () => {
    const first = make();
    const { uploadId } = await first.start("s", "m", { ...start, name: "a.txt", size: 6, mtimeMs: 7 });
    await first.append("s", uploadId, 0, Buffer.from("abc"));
    const second = make();
    const again = await second.start("s2", "m", { ...start, name: "a.txt", size: 6, mtimeMs: 7 });
    expect(again.receivedBytes).toBe(3);
    await second.append("s2", again.uploadId, 3, Buffer.from("def"));
    await second.finish("s2", again.uploadId);
    expect(await readFile(join(root, "a.txt"), "utf8")).toBe("abcdef");
    const other = await make().start("s3", "someone-else", { ...start, name: "b.txt", size: 6, mtimeMs: 7 });
    expect(other.receivedBytes).toBe(0);
  });

  it("does not resume for another member", async () => {
    const first = make();
    const { uploadId } = await first.start("s", "m", { ...start, name: "a.txt", size: 6 });
    await first.append("s", uploadId, 0, Buffer.from("abc"));
    const stranger = await make().start("s2", "other", { ...start, name: "a.txt", size: 6 });
    expect(stranger.finalName).toBe("a (1).txt");
    expect(stranger.receivedBytes).toBe(0);
  });

  it("never overwrites an existing file", async () => {
    await mkdir(root, { recursive: true });
    await writeFile(join(root, "a.txt"), "old");
    const receiver = make();
    const started = await receiver.start("s", "m", { ...start, name: "a.txt", size: 1 });
    expect(started.finalName).toBe("a (1).txt");
    await receiver.append("s", started.uploadId, 0, Buffer.from("x"));
    expect((await receiver.finish("s", started.uploadId)).finalName).toBe("a (1).txt");
    expect(await readFile(join(root, "a.txt"), "utf8")).toBe("old");
  });

  it("refuses a symlinked directory and a symlinked part file", async () => {
    await mkdir(root, { recursive: true });
    await mkdir(join(base, "outside"));
    await symlink(join(base, "outside"), join(root, "Pics"));
    await symlink(join(base, "outside", "t"), join(root, "a.txt.codebot-part"));
    const receiver = make();
    const folder = await receiver.start("s", "m", {
      ...start,
      name: "f.txt",
      size: 1,
      folderId: "d",
      relPath: "Pics/f.txt",
    });
    expect(folder.finalName).toBe("Pics (1)/f.txt");
    const file = await receiver.start("s", "m", { ...start, name: "a.txt", size: 1 });
    expect(file.finalName).toBe("a (1).txt");
    expect(await readdir(join(base, "outside"))).toEqual([]);
  });

  it("applies the size caps and the active upload limit", async () => {
    const receiver = make({ maxFileBytes: 10, maxSessionBytes: 15 });
    await expect(receiver.start("s", "m", { ...start, name: "big", size: 11 })).rejects.toMatchObject({
      code: "too_large",
    });
    await receiver.start("s", "m", { ...start, name: "a", size: 10 });
    await expect(receiver.start("s", "m", { ...start, name: "b", size: 10 })).rejects.toMatchObject({
      code: "too_large",
    });
    const limited = make();
    for (const name of ["a", "b", "c"]) await limited.start("t", "m", { ...start, name, size: 1 });
    await expect(limited.start("t", "m", { ...start, name: "d", size: 1 })).rejects.toMatchObject({
      code: "rate_limited",
    });
  });

  it("refuses a start when the disk is nearly full", async () => {
    const receiver = make({ freeBytes: async () => 100 });
    await expect(receiver.start("s", "m", { ...start, name: "a", size: 1 })).rejects.toMatchObject({
      code: "disk_full",
    });
  });

  it("checks the sha-256 at the end", async () => {
    const receiver = make();
    const { uploadId } = await receiver.start("s", "m", { ...start, name: "a", size: 1, sha256: "0".repeat(64) });
    await receiver.append("s", uploadId, 0, Buffer.from("x"));
    await expect(receiver.finish("s", uploadId)).rejects.toMatchObject({ code: "failed" });
    expect(await readdir(root)).toEqual([]);
  });

  it("deletes partial files when the session closes and when the upload is idle", async () => {
    const receiver = make({ idleMs: 30 });
    const idle = await receiver.start("s", "m", { ...start, name: "idle", size: 2 });
    await vi.waitFor(async () => expect(await readdir(root)).toEqual([]));
    await expect(receiver.append("s", idle.uploadId, 0, Buffer.from("x"))).rejects.toMatchObject({ code: "expired" });
    const open = make();
    const { uploadId } = await open.start("s", "m", { ...start, name: "a", size: 2 });
    await open.append("s", uploadId, 0, Buffer.from("x"));
    await open.closeSession("s");
    expect(await readdir(root)).toEqual([]);
    expect(() => open.status("s", uploadId)).toThrow(RemoteFileError);
  });

  it("does not let one session use the upload of another", async () => {
    const receiver = make();
    const { uploadId } = await receiver.start("s", "m", { ...start, name: "a", size: 1 });
    expect(() => receiver.status("other", uploadId)).toThrow(RemoteFileError);
  });

  it("removes stale partial files at start-up", async () => {
    await mkdir(root, { recursive: true });
    await writeFile(join(root, "old.bin.codebot-part"), "x");
    await writeFile(join(root, "keep.txt"), "x");
    await make({ now: () => Date.now() + 25 * 3_600_000 }).sweepStale();
    expect(await readdir(root)).toEqual(["keep.txt"]);
  });
});
