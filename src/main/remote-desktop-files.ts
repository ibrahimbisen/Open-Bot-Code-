import { createHash, randomBytes } from "node:crypto";
import { constants, createReadStream } from "node:fs";
import {
  link,
  lstat,
  mkdir,
  open,
  readdir,
  readFile,
  realpath,
  rename,
  rm,
  stat,
  statfs,
  utimes,
  writeFile,
} from "node:fs/promises";
import { isAbsolute, join, relative, sep } from "node:path";
import {
  REMOTE_FILE_CHUNK_BYTES,
  REMOTE_FILE_MAX_ACTIVE_UPLOADS,
  REMOTE_FILE_MAX_DEPTH,
  REMOTE_FILE_MAX_DROP_BYTES,
  REMOTE_FILE_MAX_DROP_FILES,
  REMOTE_FILE_MAX_FILE_BYTES,
  REMOTE_FILE_MAX_PATH_LENGTH,
  REMOTE_FILE_MAX_SEGMENT_BYTES,
  REMOTE_FILE_MAX_SESSION_BYTES,
  type RemoteFileErrorCode,
  type RemoteFileUploadDone,
  type RemoteFileUploadStart,
  type RemoteFileUploadStarted,
  type RemoteFileUploadStatus,
} from "@codebot/contracts/remote-file-transfer";
import { z } from "zod";

const PART_SUFFIX = ".codebot-part";
const META_SUFFIX = ".codebot-part.json";
const IDLE_MS = 15 * 60_000;
const STALE_PART_MS = 24 * 60 * 60_000;
const KEEP_FREE_BYTES = 1024 ** 3;
const NO_FOLLOW = constants.O_NOFOLLOW ?? 0;
const RESERVED_NAMES = /^(con|prn|aux|nul|com[1-9]|lpt[1-9])(\..*)?$/i;
const FORBIDDEN_PUNCTUATION = /[<>:"|?*]/;

function hasControlCharacter(segment: string): boolean {
  for (const character of segment) {
    const code = character.codePointAt(0) ?? 0;
    if (code < 0x20 || code === 0x7f) return true;
  }
  return false;
}

const sha256Pattern = /^[0-9a-f]{64}$/i;
export const uploadStartSchema = z
  .object({
    name: z.string().min(1).max(REMOTE_FILE_MAX_PATH_LENGTH),
    size: z.number().int().min(0).max(Number.MAX_SAFE_INTEGER),
    mtimeMs: z.number().finite().min(0).max(8.64e15).optional(),
    sha256: z.string().regex(sha256Pattern).optional(),
    conflict: z.enum(["rename", "skip"]),
    folderId: z
      .string()
      .regex(/^[A-Za-z0-9-]{1,64}$/)
      .optional(),
    relPath: z.string().min(1).max(REMOTE_FILE_MAX_PATH_LENGTH).optional(),
  })
  .strict() satisfies z.ZodType<RemoteFileUploadStart>;

export class RemoteFileError extends Error {
  readonly code: RemoteFileErrorCode;
  readonly status: number;
  readonly receivedBytes?: number;
  constructor(code: RemoteFileErrorCode, status: number, receivedBytes?: number) {
    super(code);
    this.name = "RemoteFileError";
    this.code = code;
    this.status = status;
    if (receivedBytes !== undefined) this.receivedBytes = receivedBytes;
  }
}

const badName = () => new RemoteFileError("bad_name", 400);

export function safeRelativeSegments(input: string): string[] {
  if (input.length === 0 || input.length > REMOTE_FILE_MAX_PATH_LENGTH) throw badName();
  const segments = input.normalize("NFC").split(/[\\/]/);
  if (segments.length > REMOTE_FILE_MAX_DEPTH) throw badName();
  for (const segment of segments) {
    if (
      segment === "" ||
      segment === "." ||
      segment === ".." ||
      hasControlCharacter(segment) ||
      FORBIDDEN_PUNCTUATION.test(segment) ||
      /[. ]$/.test(segment) ||
      RESERVED_NAMES.test(segment) ||
      Buffer.byteLength(segment, "utf8") > REMOTE_FILE_MAX_SEGMENT_BYTES ||
      segment.endsWith(PART_SUFFIX) ||
      segment.endsWith(META_SUFFIX)
    ) {
      throw badName();
    }
  }
  return segments;
}

export function numberedName(name: string, number: number): string {
  if (number === 0) return name;
  const dot = name.lastIndexOf(".");
  const [base, extension] = dot > 0 ? [name.slice(0, dot), name.slice(dot)] : [name, ""];
  return `${base} (${number})${extension}`;
}

const partMetaSchema = z.object({
  version: z.literal(1),
  idHash: z.string(),
  memberHash: z.string(),
  name: z.string(),
  size: z.number(),
  mtimeMs: z.number(),
});
type PartMeta = z.infer<typeof partMetaSchema>;

interface Upload {
  id: string;
  sessionKey: string;
  memberHash: string;
  directory: string;
  fileName: string;
  baseName: string;
  requested: string;
  folders: string[];
  size: number;
  mtimeMs: number;
  sha256: string | undefined;
  hash: ReturnType<typeof createHash> | null;
  received: number;
  state: "open" | "finished" | "cancelled" | "failed";
  busy: boolean;
  folderId: string | undefined;
  idle: ReturnType<typeof setTimeout> | null;
}

interface Drop {
  folderName: string;
  bytes: number;
  files: number;
}

export interface RemoteDesktopFileReceiverOptions {
  root: () => string;
  now?: () => number;
  idleMs?: number;
  maxFileBytes?: number;
  maxDropBytes?: number;
  maxSessionBytes?: number;
  freeBytes?: (directory: string) => Promise<number | null>;
}

export class RemoteDesktopFileReceiver {
  readonly #options: RemoteDesktopFileReceiverOptions;
  readonly #uploads = new Map<string, Upload>();
  readonly #drops = new Map<string, Drop>();
  readonly #sessionBytes = new Map<string, number>();

  constructor(options: RemoteDesktopFileReceiverOptions) {
    this.#options = options;
  }

  get chunkBytes(): number {
    return REMOTE_FILE_CHUNK_BYTES;
  }

  get maxFileBytes(): number {
    return this.#options.maxFileBytes ?? REMOTE_FILE_MAX_FILE_BYTES;
  }

  async start(sessionKey: string, memberId: string, request: RemoteFileUploadStart): Promise<RemoteFileUploadStarted> {
    const maxFile = this.maxFileBytes;
    if (request.size > maxFile) throw new RemoteFileError("too_large", 413);
    const segments = safeRelativeSegments(request.relPath ?? request.name);
    const leaf = request.relPath === undefined ? safeRelativeSegments(request.name) : segments;
    if (request.relPath === undefined && leaf.length !== 1) throw badName();
    if (request.relPath !== undefined && request.folderId === undefined) throw badName();
    const active = [...this.#uploads.values()].filter(
      (upload) => upload.sessionKey === sessionKey && upload.state === "open",
    );
    if (active.length >= REMOTE_FILE_MAX_ACTIVE_UPLOADS) throw new RemoteFileError("rate_limited", 429);
    const memberHash = hashOf(memberId);
    const matching = active.find(
      (upload) =>
        upload.memberHash === memberHash &&
        upload.requested === segments.join("/") &&
        upload.size === request.size &&
        upload.mtimeMs === (request.mtimeMs ?? 0) &&
        !upload.busy,
    );
    if (matching) {
      this.#touch(matching);
      return this.#started(matching);
    }
    const sessionTotal = (this.#sessionBytes.get(sessionKey) ?? 0) + request.size;
    if (sessionTotal > (this.#options.maxSessionBytes ?? REMOTE_FILE_MAX_SESSION_BYTES)) {
      throw new RemoteFileError("too_large", 413);
    }
    const drop = request.folderId === undefined ? undefined : this.#dropFor(sessionKey, request.folderId);
    if (drop) {
      if (drop.files + 1 > REMOTE_FILE_MAX_DROP_FILES) throw new RemoteFileError("too_large", 413);
      if (drop.bytes + request.size > (this.#options.maxDropBytes ?? REMOTE_FILE_MAX_DROP_BYTES)) {
        throw new RemoteFileError("too_large", 413);
      }
    }
    const root = await this.#realRoot();
    const [first] = segments;
    const name = segments.at(-1);
    if (first === undefined || name === undefined) throw badName();
    const topFolder = drop && segments.length > 1 ? await this.#claimFolder(root, drop, first) : null;
    const directories = topFolder === null ? segments.slice(0, -1) : [topFolder, ...segments.slice(1, -1)];
    const directory = await this.#ensureDirectory(root, directories);
    await this.#checkSpace(directory, request.size);
    const claimed = await this.#claimName(directory, name, memberHash, request);
    if (claimed.skipped) {
      return {
        uploadId: "",
        chunkBytes: this.chunkBytes,
        receivedBytes: request.size,
        finalName: claimed.fileName,
        skipped: true,
      };
    }
    const upload: Upload = {
      id: randomBytes(16).toString("hex"),
      sessionKey,
      memberHash,
      directory,
      fileName: claimed.fileName,
      baseName: name,
      requested: segments.join("/"),
      folders: directories,
      size: request.size,
      mtimeMs: request.mtimeMs ?? 0,
      sha256: request.sha256?.toLowerCase(),
      hash: request.sha256 ? createHash("sha256") : null,
      received: claimed.received,
      state: "open",
      busy: false,
      folderId: request.folderId,
      idle: null,
    };
    await writeFile(join(directory, upload.fileName + META_SUFFIX), JSON.stringify(metaOf(upload)), { mode: 0o600 });
    if (upload.hash && upload.received > 0) await this.#rehash(upload);
    this.#uploads.set(upload.id, upload);
    this.#sessionBytes.set(sessionKey, sessionTotal);
    if (drop) {
      drop.files += 1;
      drop.bytes += request.size;
    }
    this.#touch(upload);
    return this.#started(upload);
  }

  status(sessionKey: string, uploadId: string): RemoteFileUploadStatus {
    const upload = this.#get(sessionKey, uploadId);
    return { receivedBytes: upload.received, size: upload.size, state: upload.state };
  }

  async append(
    sessionKey: string,
    uploadId: string,
    offset: number,
    chunk: Buffer,
  ): Promise<{ receivedBytes: number }> {
    const upload = this.#get(sessionKey, uploadId);
    if (upload.state !== "open") throw new RemoteFileError("expired", 404);
    if (upload.busy) throw new RemoteFileError("rate_limited", 429);
    if (offset !== upload.received) throw new RemoteFileError("offset_mismatch", 409, upload.received);
    if (chunk.length === 0 || chunk.length > REMOTE_FILE_CHUNK_BYTES || upload.received + chunk.length > upload.size) {
      throw new RemoteFileError("too_large", 413, upload.received);
    }
    upload.busy = true;
    this.#touch(upload);
    try {
      const handle = await open(join(upload.directory, upload.fileName + PART_SUFFIX), constants.O_WRONLY | NO_FOLLOW);
      try {
        await handle.write(chunk, 0, chunk.length, offset);
      } finally {
        await handle.close();
      }
      upload.hash?.update(chunk);
      upload.received += chunk.length;
      return { receivedBytes: upload.received };
    } catch (error) {
      if (isNodeError(error, "ENOSPC")) throw new RemoteFileError("disk_full", 507, upload.received);
      throw new RemoteFileError("failed", 500, upload.received);
    } finally {
      upload.busy = false;
    }
  }

  async finish(sessionKey: string, uploadId: string): Promise<RemoteFileUploadDone> {
    const upload = this.#get(sessionKey, uploadId);
    if (upload.state !== "open") throw new RemoteFileError("expired", 404);
    if (upload.busy) throw new RemoteFileError("rate_limited", 429);
    if (upload.received !== upload.size) throw new RemoteFileError("offset_mismatch", 409, upload.received);
    upload.busy = true;
    const part = join(upload.directory, upload.fileName + PART_SUFFIX);
    try {
      if (upload.hash && upload.hash.digest("hex") !== upload.sha256) {
        await this.#discard(upload, "failed");
        throw new RemoteFileError("failed", 422);
      }
      const handle = await open(part, constants.O_WRONLY | NO_FOLLOW);
      try {
        await handle.sync();
      } finally {
        await handle.close();
      }
      if (upload.mtimeMs > 0) {
        const seconds = upload.mtimeMs / 1000;
        await utimes(part, seconds, seconds).catch(() => undefined);
      }
      const finalName = await this.#publish(upload, part);
      upload.fileName = finalName;
      upload.state = "finished";
      this.#clear(upload);
      await rm(join(upload.directory, `${finalName}${META_SUFFIX}`), { force: true }).catch(() => undefined);
      return { finalName: [...upload.folders, finalName].join("/"), bytes: upload.size };
    } catch (error) {
      if (error instanceof RemoteFileError) throw error;
      if (isNodeError(error, "ENOSPC")) throw new RemoteFileError("disk_full", 507);
      throw new RemoteFileError("failed", 500);
    } finally {
      upload.busy = false;
    }
  }

  async cancel(sessionKey: string, uploadId: string): Promise<void> {
    const upload = this.#get(sessionKey, uploadId);
    if (upload.state === "open") await this.#discard(upload, "cancelled");
  }

  async closeSession(sessionKey: string): Promise<void> {
    for (const upload of [...this.#uploads.values()]) {
      if (upload.sessionKey === sessionKey && upload.state === "open") await this.#discard(upload, "cancelled");
    }
    for (const [id, upload] of this.#uploads) if (upload.sessionKey === sessionKey) this.#uploads.delete(id);
    for (const key of [...this.#drops.keys()]) if (key.startsWith(`${sessionKey}\n`)) this.#drops.delete(key);
    this.#sessionBytes.delete(sessionKey);
  }

  async sweepStale(): Promise<void> {
    const now = (this.#options.now ?? Date.now)();
    const walk = async (directory: string, depth: number): Promise<void> => {
      const entries = await readdir(directory, { withFileTypes: true }).catch(() => []);
      for (const entry of entries) {
        const path = join(directory, entry.name);
        if (entry.isDirectory() && depth < REMOTE_FILE_MAX_DEPTH) await walk(path, depth + 1);
        else if (entry.isFile() && (entry.name.endsWith(PART_SUFFIX) || entry.name.endsWith(META_SUFFIX))) {
          const info = await stat(path).catch(() => null);
          if (info && now - info.mtimeMs > STALE_PART_MS) await rm(path, { force: true }).catch(() => undefined);
        }
      }
    };
    const root = this.#options.root();
    if (
      await lstat(root).then(
        (info) => info.isDirectory() && !info.isSymbolicLink(),
        () => false,
      )
    )
      await walk(root, 0);
  }

  #get(sessionKey: string, uploadId: string): Upload {
    const upload = this.#uploads.get(uploadId);
    if (!upload || upload.sessionKey !== sessionKey) throw new RemoteFileError("expired", 404);
    return upload;
  }

  #started(upload: Upload): RemoteFileUploadStarted {
    return {
      uploadId: upload.id,
      chunkBytes: this.chunkBytes,
      receivedBytes: upload.received,
      finalName: [...upload.folders, upload.fileName].join("/"),
    };
  }

  #touch(upload: Upload): void {
    this.#clear(upload);
    upload.idle = setTimeout(() => void this.#discard(upload, "cancelled"), this.#options.idleMs ?? IDLE_MS);
    upload.idle.unref?.();
  }

  #clear(upload: Upload): void {
    if (upload.idle) clearTimeout(upload.idle);
    upload.idle = null;
  }

  async #discard(upload: Upload, state: "cancelled" | "failed"): Promise<void> {
    upload.state = state;
    this.#clear(upload);
    this.#sessionBytes.set(
      upload.sessionKey,
      Math.max(0, (this.#sessionBytes.get(upload.sessionKey) ?? 0) - upload.size),
    );
    await rm(join(upload.directory, upload.fileName + PART_SUFFIX), { force: true }).catch(() => undefined);
    await rm(join(upload.directory, upload.fileName + META_SUFFIX), { force: true }).catch(() => undefined);
  }

  #dropFor(sessionKey: string, folderId: string): Drop {
    const key = `${sessionKey}\n${folderId}`;
    let drop = this.#drops.get(key);
    if (!drop) {
      drop = { folderName: "", bytes: 0, files: 0 };
      this.#drops.set(key, drop);
    }
    return drop;
  }

  async #realRoot(): Promise<string> {
    const root = this.#options.root();
    if (!isAbsolute(root)) throw new RemoteFileError("failed", 500);
    await mkdir(root, { recursive: true, mode: 0o755 });
    return realpath(root);
  }

  async #claimFolder(root: string, drop: Drop, wanted: string): Promise<string> {
    if (drop.folderName) return drop.folderName;
    for (let number = 0; number < 1000; number += 1) {
      const candidate = numberedName(wanted, number);
      try {
        await mkdir(join(root, candidate), { mode: 0o755 });
        drop.folderName = candidate;
        return candidate;
      } catch (error) {
        if (!isNodeError(error, "EEXIST")) throw new RemoteFileError("failed", 500);
      }
    }
    throw new RemoteFileError("failed", 500);
  }

  async #ensureDirectory(root: string, segments: readonly string[]): Promise<string> {
    let current = root;
    for (const segment of segments) {
      current = join(current, segment);
      const info = await lstat(current).catch(() => null);
      if (info === null) await mkdir(current, { mode: 0o755 }).catch(() => undefined);
      const made = await lstat(current).catch(() => null);
      if (!made || made.isSymbolicLink() || !made.isDirectory()) throw badName();
    }
    const real = await realpath(current).catch(() => null);
    const inside = real === null ? "" : relative(root, real);
    if (real === null || inside === ".." || inside.startsWith(`..${sep}`) || isAbsolute(inside)) throw badName();
    return real;
  }

  async #checkSpace(directory: string, size: number): Promise<void> {
    const free = this.#options.freeBytes
      ? await this.#options.freeBytes(directory)
      : await statfs(directory).then(
          (info) => Number(info.bavail) * Number(info.bsize),
          () => null,
        );
    if (free !== null && free < size + KEEP_FREE_BYTES) throw new RemoteFileError("disk_full", 507);
  }

  async #claimName(
    directory: string,
    name: string,
    memberHash: string,
    request: RemoteFileUploadStart,
  ): Promise<{ fileName: string; received: number; skipped?: boolean }> {
    for (let number = 0; number < 1000; number += 1) {
      const candidate = numberedName(name, number);
      if (Buffer.byteLength(candidate, "utf8") > REMOTE_FILE_MAX_SEGMENT_BYTES + 12) throw badName();
      const target = join(directory, candidate);
      const existing = await lstat(target).catch(() => null);
      if (existing) {
        if (
          request.conflict === "skip" &&
          existing.isFile() &&
          existing.size === request.size &&
          request.mtimeMs !== undefined &&
          Math.floor(existing.mtimeMs / 1000) === Math.floor(request.mtimeMs / 1000)
        ) {
          return { fileName: candidate, received: request.size, skipped: true };
        }
        continue;
      }
      const partPath = target + PART_SUFFIX;
      const resumed = await this.#resumable(directory, candidate, memberHash, request);
      if (resumed !== null) return { fileName: candidate, received: resumed };
      if (await lstat(partPath).catch(() => null)) continue;
      try {
        const handle = await open(
          partPath,
          constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | NO_FOLLOW,
          0o600,
        );
        await handle.close();
        return { fileName: candidate, received: 0 };
      } catch (error) {
        if (isNodeError(error, "EEXIST")) continue;
        if (isNodeError(error, "ENOSPC")) throw new RemoteFileError("disk_full", 507);
        throw new RemoteFileError("failed", 500);
      }
    }
    throw new RemoteFileError("failed", 500);
  }

  async #resumable(
    directory: string,
    candidate: string,
    memberHash: string,
    request: RemoteFileUploadStart,
  ): Promise<number | null> {
    const partPath = join(directory, candidate + PART_SUFFIX);
    const [part, text] = await Promise.all([
      lstat(partPath).catch(() => null),
      readFile(join(directory, candidate + META_SUFFIX), "utf8").catch(() => null),
    ]);
    if (!part?.isFile() || text === null) return null;
    const parsed = parseMeta(text);
    if (parsed === null) return null;
    const meta = parsed;
    const owner = [...this.#uploads.values()].some(
      (upload) => upload.state === "open" && upload.directory === directory && upload.fileName === candidate,
    );
    if (
      owner ||
      meta.memberHash !== memberHash ||
      meta.size !== request.size ||
      meta.mtimeMs !== (request.mtimeMs ?? 0) ||
      meta.name !== candidate
    ) {
      return null;
    }
    const received = Math.min(part.size, request.size);
    if (part.size > received)
      await open(partPath, constants.O_WRONLY | NO_FOLLOW).then(async (handle) => {
        await handle.truncate(received);
        await handle.close();
      });
    return received;
  }

  async #rehash(upload: Upload): Promise<void> {
    const hash = createHash("sha256");
    const stream = createReadStream(join(upload.directory, upload.fileName + PART_SUFFIX), {
      end: upload.received - 1,
    });
    for await (const piece of stream) {
      if (Buffer.isBuffer(piece)) hash.update(piece);
    }
    upload.hash = hash;
  }

  async #publish(upload: Upload, part: string): Promise<string> {
    for (let number = 0; number < 1000; number += 1) {
      const candidate = number === 0 ? upload.fileName : numberedName(upload.baseName, number);
      const target = join(upload.directory, candidate);
      if (number > 0 && (await lstat(target).catch(() => null))) continue;
      try {
        await link(part, target);
        await rm(part, { force: true });
        return candidate;
      } catch (error) {
        if (isNodeError(error, "EEXIST")) continue;
        if (await lstat(target).catch(() => null)) {
          if (candidate === upload.fileName) throw error;
          continue;
        }
        await rename(part, target);
        return candidate;
      }
    }
    throw new RemoteFileError("failed", 500);
  }
}

function parseMeta(text: string): PartMeta | null {
  try {
    const parsed = partMetaSchema.safeParse(JSON.parse(text));
    return parsed.success ? parsed.data : null;
  } catch {
    return null;
  }
}

function hashOf(value: string): string {
  return createHash("sha256").update(value).digest("hex");
}

function metaOf(upload: Upload): PartMeta {
  return {
    version: 1,
    idHash: hashOf(upload.id),
    memberHash: upload.memberHash,
    name: upload.fileName,
    size: upload.size,
    mtimeMs: upload.mtimeMs,
  };
}

function isNodeError(error: unknown, code: string): boolean {
  return error instanceof Error && "code" in error && error.code === code;
}
