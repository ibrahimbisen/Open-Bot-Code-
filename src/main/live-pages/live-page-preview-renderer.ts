import { randomBytes } from "node:crypto";
import { LIVE_PAGE_PREVIEW_URL_LIMIT, LIVE_PAGE_PREVIEW_URL_PREFIX } from "@codebot/contracts/ipc";
import { LIVE_PAGE_SCHEME } from "@codebot/contracts/live-page-bridge";
import { Effect, Schema } from "effect";
import { app, BrowserWindow, session as electronSession, type NativeImage, type Session } from "electron";
import { usesX11Windows } from "../linux-wayland-output";
import { LIVE_PAGE_PREVIEW_POLICY, livePagePreviewHtml } from "./live-page-preview-page";
import type { LiveStorage } from "./live-page-types";

const PARTITION = "codebot-live-preview";
const WIDTH = 1024;
const HEIGHT = 640;
const IMAGE_WIDTH = 720;
const IMAGE_HEIGHT = 450;
const JPEG_QUALITIES = [80, 60, 35];
const BLANK_SAMPLE = { width: 32, height: 20 };
const BLANK_TOLERANCE = 2;
const DRAW_TIMEOUT = "8 seconds";
const MEMORY_CHECK = "250 millis";
const MEMORY_LIMIT_KB = 400 * 1024;
const SETTLE_WORLD = 1_021;
const SETTLE_SCRIPT = `new Promise((resolve) => setTimeout(() =>
  requestAnimationFrame(() => requestAnimationFrame(() => resolve(true))), 500))`;
const DEAD_PROXY = { mode: "fixed_servers", proxyRules: "127.0.0.1:9", proxyBypassRules: "<-loopback>" } as const;
const PREVIEW_FRAME = /^blob:|^data:/u;

export class LivePagePreviewFailed extends Schema.TaggedError<LivePagePreviewFailed>()("LivePagePreviewFailed", {
  reason: Schema.String,
}) {}

const failed = (reason: string) => new LivePagePreviewFailed({ reason });

interface Drawing {
  url: string;
  html: string | null;
  window: BrowserWindow;
}

function overMemoryLimit(window: BrowserWindow): boolean {
  if (window.isDestroyed()) return false;
  const pid = window.webContents.getOSProcessId();
  const metric = app.getAppMetrics().find((item) => item.pid === pid);
  return (metric?.memory.workingSetSize ?? 0) > MEMORY_LIMIT_KB;
}

function stopProcess(pid: number): void {
  if (pid <= 0) return;
  try {
    process.kill(pid, "SIGKILL");
  } catch {
    return;
  }
}

function isBlank(image: NativeImage): boolean {
  const pixels = image.resize({ ...BLANK_SAMPLE, quality: "good" }).toBitmap();
  for (let at = 0; at + 3 < pixels.length; at += 4) {
    for (let channel = 0; channel < 3; channel++) {
      if (Math.abs((pixels[at + channel] ?? 0) - (pixels[channel] ?? 0)) > BLANK_TOLERANCE) return false;
    }
  }
  return true;
}

function thumbnail(image: NativeImage): string | null {
  if (image.isEmpty() || isBlank(image)) return null;
  const small = image.resize({ width: IMAGE_WIDTH, height: IMAGE_HEIGHT, quality: "good" });
  for (const quality of JPEG_QUALITIES) {
    const url = `${LIVE_PAGE_PREVIEW_URL_PREFIX}${small.toJPEG(quality).toString("base64")}`;
    if (url.length <= LIVE_PAGE_PREVIEW_URL_LIMIT) return url;
  }
  return null;
}

export class LivePagePreviewRenderer {
  #session: Promise<Session> | null = null;
  #drawing: Drawing | null = null;

  draw(html: string, storage: LiveStorage): Effect.Effect<string | null, LivePagePreviewFailed> {
    return Effect.acquireUseRelease(
      this.#open(livePagePreviewHtml(html, storage)),
      (drawing) => this.#capture(drawing),
      (drawing) => Effect.sync(() => this.#close(drawing)),
    );
  }

  cancel(): void {
    if (this.#drawing) this.#close(this.#drawing);
  }

  #open(html: string): Effect.Effect<Drawing, LivePagePreviewFailed> {
    return Effect.tryPromise({
      try: async () => {
        this.#session ??= this.#createSession();
        const session = await this.#session.catch((error) => {
          this.#session = null;
          throw error;
        });
        const window = new BrowserWindow({
          show: false,
          width: WIDTH,
          height: HEIGHT,
          useContentSize: true,
          enableLargerThanScreen: true,
          focusable: false,
          skipTaskbar: true,
          fullscreenable: false,
          frame: false,
          backgroundColor: "#ffffff",
          webPreferences: {
            session,
            sandbox: true,
            contextIsolation: true,
            nodeIntegration: false,
            nodeIntegrationInSubFrames: false,
            nodeIntegrationInWorker: false,
            webviewTag: false,
            webSecurity: true,
            allowRunningInsecureContent: false,
            navigateOnDragDrop: false,
            plugins: false,
            webgl: false,
            devTools: false,
            disableDialogs: true,
            spellcheck: false,
            backgroundThrottling: false,
            offscreen: process.platform === "linux" && !usesX11Windows(),
            autoplayPolicy: "document-user-activation-required",
          },
        });
        window.excludedFromShownWindowsMenu = true;
        const drawing: Drawing = {
          url: `${LIVE_PAGE_SCHEME}://${randomBytes(24).toString("hex")}/`,
          html,
          window,
        };
        this.#guard(drawing);
        this.#drawing = drawing;
        return drawing;
      },
      catch: () => failed("The preview window did not open."),
    });
  }

  #capture({ window, url }: Drawing): Effect.Effect<string | null, LivePagePreviewFailed> {
    const contents = window.webContents;
    const gone = Effect.callback<never, LivePagePreviewFailed>((resume) => {
      const stop = () => resume(Effect.fail(failed("The preview page stopped.")));
      contents.once("render-process-gone", stop);
      contents.once("destroyed", stop);
    });
    const drawn = Effect.tryPromise({
      try: async () => {
        await contents.loadURL(url);
        await contents.executeJavaScriptInIsolatedWorld(SETTLE_WORLD, [{ code: SETTLE_SCRIPT }]);
        return thumbnail(await contents.capturePage());
      },
      catch: () => failed("The preview page was not drawn."),
    });
    const tooMuchMemory = Effect.sleep(MEMORY_CHECK).pipe(
      Effect.andThen(
        Effect.suspend(() =>
          overMemoryLimit(window) ? Effect.fail(failed("The preview page used too much memory.")) : Effect.void,
        ),
      ),
      Effect.forever,
    );
    return Effect.raceAllFirst([drawn, gone, tooMuchMemory]).pipe(
      Effect.timeoutOrElse({
        duration: DRAW_TIMEOUT,
        orElse: () => Effect.fail(failed("The preview page took too long.")),
      }),
    );
  }

  #close(drawing: Drawing): void {
    if (this.#drawing === drawing) this.#drawing = null;
    drawing.html = null;
    const { window } = drawing;
    if (window.isDestroyed()) return;
    const pid = window.webContents.getOSProcessId();
    window.destroy();
    stopProcess(pid);
  }

  #guard({ window }: Drawing): void {
    const contents = window.webContents;
    contents.setAudioMuted(true);
    contents.setWebRTCIPHandlingPolicy("disable_non_proxied_udp");
    contents.setWindowOpenHandler(() => ({ action: "deny" }));
    contents.on("will-frame-navigate", (event) => {
      if (event.isMainFrame || !PREVIEW_FRAME.test(event.url)) event.preventDefault();
    });
    contents.on("will-redirect", (event) => event.preventDefault());
    contents.on("will-attach-webview", (event) => event.preventDefault());
    contents.on("will-prevent-unload", (event) => event.preventDefault());
    contents.on("login", (event, _details, _info, callback) => {
      event.preventDefault();
      callback();
    });
  }

  async #createSession(): Promise<Session> {
    const session = electronSession.fromPartition(PARTITION, { cache: false });
    session.setPermissionRequestHandler((_contents, _permission, callback) => callback(false));
    session.setPermissionCheckHandler(() => false);
    session.setDevicePermissionHandler(() => false);
    session.setSpellCheckerEnabled(false);
    session.on("will-download", (event) => event.preventDefault());
    session.webRequest.onBeforeRequest((details, callback) =>
      callback({ cancel: !this.#allowsRequest(details.url, details.resourceType) }),
    );
    if (session.protocol.isProtocolHandled(LIVE_PAGE_SCHEME)) session.protocol.unhandle(LIVE_PAGE_SCHEME);
    session.protocol.handle(LIVE_PAGE_SCHEME, (request) => this.#respond(request));
    await session.setProxy(DEAD_PROXY);
    return session;
  }

  #allowsRequest(address: string, resourceType: string): boolean {
    if (resourceType === "mainFrame") return address === this.#drawing?.url && this.#drawing.html !== null;
    return /^(?:data|blob):/u.test(address);
  }

  #respond(request: Request): Response {
    const drawing = this.#drawing;
    const html = drawing?.html ?? null;
    if (!drawing || html === null || request.method !== "GET" || request.url !== drawing.url)
      return new Response(null, { status: 404 });
    drawing.html = null;
    return new Response(html, {
      headers: {
        "Content-Type": "text/html; charset=utf-8",
        "Cache-Control": "no-store",
        "Content-Security-Policy": LIVE_PAGE_PREVIEW_POLICY,
        "Referrer-Policy": "no-referrer",
        "X-Content-Type-Options": "nosniff",
        "X-DNS-Prefetch-Control": "off",
        "X-Frame-Options": "DENY",
      },
    });
  }
}
