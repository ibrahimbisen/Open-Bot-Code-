import {
  REMOTE_FILE_CHUNK_BYTES,
  REMOTE_FILE_ERROR_CODES,
  REMOTE_FILE_MAX_DEPTH,
  REMOTE_FILE_MAX_DROP_FILES,
  type RemoteFileErrorCode,
  type RemoteFileTransferConfig,
  type RemoteFileUploadStarted,
} from "@codebot/contracts/remote-file-transfer";
import { z } from "zod";

export type RemoteFileTransport = (request: {
  method: "GET" | "POST" | "PUT" | "DELETE";
  path: string;
  body?: Blob | string;
  contentType?: string;
  signal?: AbortSignal;
}) => Promise<{ status: number; body: string }>;

export type RemoteTransferError = RemoteFileErrorCode | "network";

export interface RemoteTransferJob {
  id: string;
  name: string;
  size: number;
  sent: number;
  state: "queued" | "sending" | "done" | "failed" | "cancelled";
  finalName?: string;
  error?: RemoteTransferError;
}

export interface RemoteTransferItem {
  file: File;
  relPath?: string;
  folderId?: string;
}

interface InternalJob extends RemoteTransferJob {
  item: RemoteTransferItem;
  abort: AbortController;
  uploadId?: string;
}

const RETRIES = 5;
const BASE = "codebot-files";

export class RemoteFileTransferClient {
  readonly #transport: RemoteFileTransport;
  readonly #onChange: (jobs: readonly RemoteTransferJob[]) => void;
  readonly #sleep: (ms: number) => Promise<void>;
  readonly #jobs: InternalJob[] = [];
  #running = false;
  #counter = 0;
  #chunkBytes = REMOTE_FILE_CHUNK_BYTES;

  constructor(options: {
    transport: RemoteFileTransport;
    onChange: (jobs: readonly RemoteTransferJob[]) => void;
    sleep?: (ms: number) => Promise<void>;
  }) {
    this.#transport = options.transport;
    this.#onChange = options.onChange;
    this.#sleep = options.sleep ?? ((ms) => new Promise((resolve) => setTimeout(resolve, ms)));
  }

  async config(): Promise<RemoteFileTransferConfig | null> {
    const answer = await this.#transport({
      method: "GET",
      path: `${BASE}/config`,
      signal: AbortSignal.timeout(5_000),
    });
    if (answer.status !== 200) return null;
    return decode(configSchema, answer.body);
  }

  enqueue(items: readonly RemoteTransferItem[]): void {
    for (const item of items) {
      this.#counter += 1;
      this.#jobs.push({
        id: `job-${this.#counter}`,
        name: item.relPath ?? item.file.name,
        size: item.file.size,
        sent: 0,
        state: "queued",
        item,
        abort: new AbortController(),
      });
    }
    this.#emit();
    void this.#run();
  }

  cancel(id: string): void {
    const job = this.#jobs.find((candidate) => candidate.id === id);
    if (!job || job.state === "done" || job.state === "failed" || job.state === "cancelled") return;
    job.abort.abort();
    if (job.state === "queued") job.state = "cancelled";
    this.#emit();
  }

  cancelAll(): void {
    for (const job of this.#jobs) this.cancel(job.id);
  }

  clearFinished(): void {
    for (let index = this.#jobs.length - 1; index >= 0; index -= 1) {
      const state = this.#jobs[index]?.state;
      if (state === "done" || state === "failed" || state === "cancelled") this.#jobs.splice(index, 1);
    }
    this.#emit();
  }

  #emit(): void {
    this.#onChange(this.#jobs.map(({ item: _item, abort: _abort, uploadId: _uploadId, ...job }) => ({ ...job })));
  }

  async #run(): Promise<void> {
    if (this.#running) return;
    this.#running = true;
    try {
      for (;;) {
        const job = this.#jobs.find((candidate) => candidate.state === "queued");
        if (!job) return;
        job.state = "sending";
        this.#emit();
        await this.#send(job);
        this.#emit();
      }
    } finally {
      this.#running = false;
    }
  }

  async #send(job: InternalJob): Promise<void> {
    const { file, relPath, folderId } = job.item;
    const signal = job.abort.signal;
    const fail = (error: RemoteTransferError) => {
      job.state = signal.aborted ? "cancelled" : "failed";
      if (!signal.aborted) job.error = error;
    };
    try {
      let started = await this.#start(job, file, relPath, folderId);
      if ("error" in started) return fail(started.error);
      if (started.skipped) {
        job.sent = job.size;
        job.state = "done";
        job.finalName = started.finalName;
        return;
      }
      job.uploadId = started.uploadId;
      this.#chunkBytes = Math.min(started.chunkBytes, REMOTE_FILE_CHUNK_BYTES);
      job.sent = started.receivedBytes;
      let failures = 0;
      while (job.sent < job.size) {
        if (signal.aborted) return fail("failed");
        const end = Math.min(job.sent + this.#chunkBytes, job.size);
        const answer = await this.#transport({
          method: "PUT",
          path: `${BASE}/uploads/${job.uploadId}?offset=${job.sent}`,
          body: file.slice(job.sent, end),
          contentType: "application/octet-stream",
          signal,
        });
        if (signal.aborted) return fail("failed");
        if (answer.status === 200) {
          const received = receivedBytes(answer.body);
          if (received === null) return fail("failed");
          job.sent = received;
          failures = 0;
          this.#emit();
          continue;
        }
        const code = errorCode(answer.body);
        if (answer.status === 409 && code === "offset_mismatch") {
          const received = receivedBytes(answer.body);
          if (received === null || received > job.size) return fail("failed");
          job.sent = received;
          this.#emit();
          continue;
        }
        if (answer.status === 0 || answer.status >= 500 || answer.status === 429) {
          if (code === "disk_full") return fail("disk_full");
          failures += 1;
          if (failures > RETRIES) return fail("network");
          await this.#sleep(Math.min(250 * 2 ** failures, 8_000));
          const recovered = await this.#recover(job);
          if (recovered === "gone") {
            started = await this.#start(job, file, relPath, folderId);
            if ("error" in started || started.skipped) return fail("error" in started ? started.error : "failed");
            job.uploadId = started.uploadId;
            job.sent = started.receivedBytes;
          }
          continue;
        }
        return fail(code ?? "failed");
      }
      const done = await this.#finish(job);
      if ("error" in done) return fail(done.error);
      job.finalName = done.finalName;
      job.state = "done";
    } finally {
      if (job.state === "cancelled" && job.uploadId) {
        void this.#transport({ method: "DELETE", path: `${BASE}/uploads/${job.uploadId}` });
      }
    }
  }

  async #start(
    job: InternalJob,
    file: File,
    relPath: string | undefined,
    folderId: string | undefined,
  ): Promise<RemoteFileUploadStarted | { error: RemoteTransferError }> {
    for (let attempt = 0; attempt <= RETRIES; attempt += 1) {
      const answer = await this.#transport({
        method: "POST",
        path: `${BASE}/uploads`,
        body: JSON.stringify({
          name: file.name,
          size: file.size,
          ...(file.lastModified > 0 ? { mtimeMs: file.lastModified } : {}),
          conflict: "rename",
          ...(relPath && folderId ? { relPath, folderId } : {}),
        }),
        contentType: "application/json",
        signal: job.abort.signal,
      });
      if (job.abort.signal.aborted) return { error: "failed" };
      if (answer.status === 200) {
        return decode(startedSchema, answer.body) ?? { error: "failed" };
      }
      if (answer.status !== 0 && answer.status < 500) return { error: errorCode(answer.body) ?? "failed" };
      await this.#sleep(Math.min(250 * 2 ** attempt, 8_000));
    }
    return { error: "network" };
  }

  async #recover(job: InternalJob): Promise<"ok" | "gone"> {
    const answer = await this.#transport({
      method: "GET",
      path: `${BASE}/uploads/${job.uploadId}`,
      signal: job.abort.signal,
    });
    if (answer.status === 404) return "gone";
    const received = answer.status === 200 ? receivedBytes(answer.body) : null;
    if (received !== null && received <= job.size) job.sent = received;
    return "ok";
  }

  async #finish(job: InternalJob): Promise<{ finalName: string } | { error: RemoteTransferError }> {
    for (let attempt = 0; attempt <= RETRIES; attempt += 1) {
      const answer = await this.#transport({
        method: "POST",
        path: `${BASE}/uploads/${job.uploadId}/finish`,
        signal: job.abort.signal,
      });
      if (answer.status === 200) {
        return decode(doneSchema, answer.body) ?? { error: "failed" };
      }
      if (answer.status !== 0 && answer.status < 500) return { error: errorCode(answer.body) ?? "failed" };
      await this.#sleep(Math.min(250 * 2 ** attempt, 8_000));
    }
    return { error: "network" };
  }
}

const receivedSchema = z.object({ receivedBytes: z.number().int().min(0) });
const errorSchema = z.object({ code: z.enum(REMOTE_FILE_ERROR_CODES) });
const configSchema = z.object({
  enabled: z.boolean(),
  chunkBytes: z.number().int(),
  maxFileBytes: z.number().int(),
  maxDropBytes: z.number().int(),
  maxDropFiles: z.number().int(),
});
const startedSchema = z.object({
  uploadId: z.string(),
  chunkBytes: z.number().int().min(1),
  receivedBytes: z.number().int().min(0),
  finalName: z.string(),
  skipped: z.boolean().optional(),
});
const doneSchema = z.object({ finalName: z.string() });

function decode<T>(schema: z.ZodType<T>, text: string): T | null {
  try {
    const result = schema.safeParse(JSON.parse(text));
    return result.success ? result.data : null;
  } catch {
    return null;
  }
}

function receivedBytes(text: string): number | null {
  return decode(receivedSchema, text)?.receivedBytes ?? null;
}

function errorCode(text: string): RemoteFileErrorCode | null {
  return decode(errorSchema, text)?.code ?? null;
}

function isFileEntry(entry: FileSystemEntry): entry is FileSystemFileEntry {
  return entry.isFile;
}

function isDirectoryEntry(entry: FileSystemEntry): entry is FileSystemDirectoryEntry {
  return entry.isDirectory;
}

export function dropEntries(data: DataTransfer): Array<FileSystemEntry | File> {
  const entries: Array<FileSystemEntry | File> = [];
  for (const item of Array.from(data.items ?? [])) {
    if (item.kind !== "file") continue;
    const entry = item.webkitGetAsEntry?.() ?? null;
    if (entry) entries.push(entry);
    else {
      const file = item.getAsFile();
      if (file) entries.push(file);
    }
  }
  if (entries.length === 0) entries.push(...Array.from(data.files ?? []));
  return entries;
}

export async function collectDroppedItems(
  entries: ReadonlyArray<FileSystemEntry | File>,
  newId: () => string = () => crypto.randomUUID(),
): Promise<RemoteTransferItem[]> {
  const items: RemoteTransferItem[] = [];
  const visit = async (entry: FileSystemEntry, path: string, folderId: string | undefined, depth: number) => {
    if (items.length >= REMOTE_FILE_MAX_DROP_FILES || depth > REMOTE_FILE_MAX_DEPTH) return;
    const here = path ? `${path}/${entry.name}` : entry.name;
    if (isFileEntry(entry)) {
      const file = await new Promise<File | null>((resolve) => entry.file(resolve, () => resolve(null)));
      if (file) items.push(folderId ? { file, relPath: here, folderId } : { file });
      return;
    }
    if (!isDirectoryEntry(entry)) return;
    const reader = entry.createReader();
    for (;;) {
      const batch = await new Promise<FileSystemEntry[]>((resolve) => reader.readEntries(resolve, () => resolve([])));
      if (batch.length === 0) break;
      for (const child of batch) await visit(child, here, folderId, depth + 1);
    }
  };
  for (const entry of entries) {
    if (entry instanceof File) items.push({ file: entry });
    else if (entry.isDirectory) await visit(entry, "", newId(), 0);
    else await visit(entry, "", undefined, 0);
  }
  return items;
}
