import { createHash } from "node:crypto";
import { Effect } from "effect";
import { type RemoteViewerParents, remoteViewerParentTest } from "./remote-desktop-viewer-parents";

const CLIPBOARD_CHECK_MS = 500;
const COPY_RETRY_MAX_MS = 15_000;
const LOCK_TRIES = 3;
const LOCK_DELAY_MS = 33;
const IMAGE_CHECK_EVERY = 4;
export const MAX_CLIPBOARD_IMAGE_BYTES = 20 * 1024 * 1024;
export const MAX_CLIPBOARD_IMAGE_SIDE = 8192;
const PNG_MAGIC = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

export interface RemoteDesktopCopy {
  version: number;
  text?: string;
  image?: { bytes: number };
}

export async function retryClipboard<T>(
  operation: () => T | Promise<T>,
  options: { tries?: number; delayMs?: number } = {},
): Promise<T> {
  const tries = options.tries ?? LOCK_TRIES;
  for (let attempt = 1; ; attempt += 1) {
    try {
      return await operation();
    } catch (error) {
      if (attempt >= tries) throw error;
      await new Promise((resolve) => setTimeout(resolve, options.delayMs ?? LOCK_DELAY_MS));
    }
  }
}

export function pngSize(bytes: Buffer): { width: number; height: number } | null {
  if (bytes.length < 24 || !bytes.subarray(0, 8).equals(PNG_MAGIC) || bytes.toString("latin1", 12, 16) !== "IHDR") {
    return null;
  }
  return { width: bytes.readUInt32BE(16), height: bytes.readUInt32BE(20) };
}

export function acceptablePng(bytes: Buffer): boolean {
  const size = pngSize(bytes);
  return (
    bytes.length > 0 &&
    bytes.length <= MAX_CLIPBOARD_IMAGE_BYTES &&
    size !== null &&
    size.width > 0 &&
    size.height > 0 &&
    size.width <= MAX_CLIPBOARD_IMAGE_SIDE &&
    size.height <= MAX_CLIPBOARD_IMAGE_SIDE
  );
}

function digest(bytes: Buffer): string {
  return createHash("sha256").update(bytes).digest("hex");
}

export class RemoteDesktopClipboardWatch {
  readonly #read: () => Promise<string>;
  readonly #readImage: (() => Promise<Buffer | null>) | undefined;
  readonly #imageEvery: number;
  readonly #maxBytes: number;
  readonly #listeners = new Set<() => void>();
  #timer: ReturnType<typeof setInterval> | null = null;
  #text = "";
  #image: Buffer | null = null;
  #imageHash = "";
  #ticks = 0;
  #version = 0;
  #generation = 0;
  #writes = 0;
  #checking = false;
  #baselined = false;

  constructor(
    read: () => Promise<string>,
    maxBytes: number,
    options: { readImage?: () => Promise<Buffer | null>; imageEvery?: number } = {},
  ) {
    this.#read = read;
    this.#maxBytes = maxBytes;
    this.#readImage = options.readImage;
    this.#imageEvery = options.imageEvery ?? IMAGE_CHECK_EVERY;
  }

  start(): void {
    if (this.#timer) return;
    this.#text = "";
    this.#image = null;
    this.#imageHash = "";
    this.#ticks = 0;
    this.#baselined = false;
    this.#generation += 1;
    this.#timer = setInterval(() => void this.#check(), CLIPBOARD_CHECK_MS);
    this.#timer.unref?.();
    void this.#check();
  }

  stop(): void {
    if (this.#timer) clearInterval(this.#timer);
    this.#timer = null;
    this.#text = "";
    this.#image = null;
    this.#imageHash = "";
    this.#generation += 1;
    for (const listener of [...this.#listeners]) listener();
  }

  write(text: string, writer: (text: string) => void | Promise<void>): Effect.Effect<void> {
    return Effect.acquireUseRelease(
      Effect.sync(() => {
        this.#writes += 1;
        this.#generation += 1;
      }),
      () => Effect.tryPromise(async () => retryClipboard(() => writer(text))).pipe(Effect.ignore),
      () =>
        Effect.sync(() => {
          this.#writes -= 1;
          this.#generation += 1;
          if (this.#timer) {
            this.#text = text;
            this.#image = null;
            this.#imageHash = "";
          }
        }),
    );
  }

  writeImage(png: Buffer, writer: (png: Buffer) => void | Promise<void>): Effect.Effect<boolean> {
    return Effect.acquireUseRelease(
      Effect.sync(() => {
        this.#writes += 1;
        this.#generation += 1;
      }),
      () =>
        Effect.tryPromise(async () => retryClipboard(() => writer(png))).pipe(
          Effect.as(true),
          Effect.catch(() => Effect.succeed(false)),
        ),
      () =>
        Effect.sync(() => {
          this.#writes -= 1;
          this.#generation += 1;
          if (this.#timer) {
            this.#text = "";
            this.#imageHash = digest(png);
            this.#image = null;
          }
        }),
    );
  }

  image(version: number): Buffer | null {
    return this.#timer && version === this.#version ? this.#image : null;
  }

  current(): RemoteDesktopCopy {
    return { version: this.#version };
  }

  waitForChange(after: number, timeoutMs: number): Effect.Effect<RemoteDesktopCopy | null> {
    return Effect.callback<RemoteDesktopCopy | null>((resume) => {
      if (this.#version > after) {
        resume(Effect.succeed(this.#copy()));
        return;
      }
      const finish = () => {
        cleanup();
        resume(Effect.succeed(this.#timer && this.#version > after ? this.#copy() : null));
      };
      const timeout = setTimeout(finish, timeoutMs);
      const cleanup = () => {
        clearTimeout(timeout);
        this.#listeners.delete(finish);
      };
      this.#listeners.add(finish);
      return Effect.sync(cleanup);
    });
  }

  #copy(): RemoteDesktopCopy {
    const text = this.#text;
    if (text && Buffer.byteLength(text, "utf8") <= this.#maxBytes) return { version: this.#version, text };
    const image = this.#image;
    return image && image.length <= MAX_CLIPBOARD_IMAGE_BYTES
      ? { version: this.#version, image: { bytes: image.length } }
      : { version: this.#version };
  }

  async #check(): Promise<void> {
    if (this.#checking || this.#writes > 0 || !this.#timer) return;
    this.#checking = true;
    const generation = this.#generation;
    try {
      const text = await retryClipboard(() => this.#read()).catch(() => null);
      if (text === null || generation !== this.#generation || this.#writes > 0 || !this.#timer) return;
      const tick = this.#ticks;
      this.#ticks += 1;
      let image: Buffer | null | undefined;
      if (this.#readImage && text === "" && tick % this.#imageEvery === 0) {
        image = await retryClipboard(() => this.#readImage?.() ?? null).catch(() => undefined);
        if (generation !== this.#generation || this.#writes > 0 || !this.#timer) return;
      }
      const hash = image ? digest(image) : "";
      if (!this.#baselined) {
        this.#text = text;
        this.#imageHash = hash;
        this.#baselined = true;
        return;
      }
      if (text === "" && image !== undefined) {
        if (hash === this.#imageHash && sameText(text, this.#text)) return;
        this.#text = text;
        this.#imageHash = hash;
        this.#image = image;
        this.#version += 1;
        for (const listener of [...this.#listeners]) listener();
        return;
      }
      if (sameText(text, this.#text)) return;
      this.#text = text;
      this.#image = null;
      this.#imageHash = "";
      this.#version += 1;
      for (const listener of [...this.#listeners]) listener();
    } finally {
      this.#checking = false;
    }
  }
}

function sameText(left: string, right: string): boolean {
  return left === right || left.replaceAll("\r\n", "\n") === right.replaceAll("\r\n", "\n");
}

export function remoteDesktopCopyScript(parents: RemoteViewerParents): string {
  return `{
const COPY_PARENT = ${remoteViewerParentTest(parents)};
const COPY_SESSION = /\\/sessions\\/([A-Za-z0-9-]+)\\/moonlight(?:\\/|$)/.exec(location.pathname)?.[1];
let copyOwner = null;
let copyVersion = null;
let copyPending = null;
let copyPolling = false;
const deliverCopy = () => {
  if (copyPending === null || copyOwner === null || !document.hasFocus()) return;
  const image = typeof copyPending !== "string";
  parent.postMessage(
    image
      ? { source: "codebot-moonlight", type: "clipboard-image", sessionId: COPY_SESSION, image: copyPending }
      : { source: "codebot-moonlight", type: "clipboard", sessionId: COPY_SESSION, text: copyPending },
    copyOwner,
  );
  copyPending = null;
};
const pollCopies = async () => {
  copyPolling = true;
  let failures = 0;
  while (copyOwner !== null) {
    const after = copyVersion === null ? "" : "?after=" + copyVersion;
    const response = await fetch("codebot-clipboard" + after, { cache: "no-store" }).catch(() => null);
    if (copyOwner === null) break;
    if (response?.status === 404 || response?.status === 403) break;
    if (response?.status === 204) {
      failures = 0;
      continue;
    }
    const change = response?.ok ? await response.json().catch(() => null) : null;
    if (change && Number.isSafeInteger(change.version)) {
      const baseline = copyVersion === null;
      copyVersion = change.version;
      if (!baseline && typeof change.text === "string" && change.text) {
        copyPending = change.text;
        deliverCopy();
      } else if (!baseline && Number.isSafeInteger(change.image?.bytes) && change.image.bytes > 0) {
        const picture = await fetch("codebot-clipboard/image?version=" + change.version, { cache: "no-store" })
          .then((answer) => (answer.ok ? answer.blob() : null))
          .catch(() => null);
        if (picture && copyOwner !== null && copyVersion === change.version) {
          copyPending = picture;
          deliverCopy();
        }
      }
      failures = 0;
      continue;
    }
    failures += 1;
    await new Promise((resolve) => setTimeout(resolve, Math.min(1000 * 2 ** failures, ${COPY_RETRY_MAX_MS})));
  }
  copyPolling = false;
};
addEventListener("focus", deliverCopy);
addEventListener("message", (event) => {
  if (parent === window || event.source !== parent || !COPY_PARENT(event.origin)) return;
  const data = event.data;
  if (data?.source !== "codebot" || data.type !== "clipboard-sync" || typeof data.enabled !== "boolean") return;
  copyOwner = data.enabled && COPY_SESSION ? event.origin : null;
  if (copyOwner === null) {
    copyPending = null;
    copyVersion = null;
  } else if (!copyPolling) void pollCopies();
});
}
`;
}
