import { randomBytes } from "node:crypto";
import { readFile } from "node:fs/promises";
import { basename, join } from "node:path";
import type { LivePageBounds } from "@codebot/contracts/ipc";
import {
  LIVE_PAGE_LINK_CHANNEL,
  LIVE_PAGE_LINK_LIMIT,
  LIVE_PAGE_MESSAGE_CHANNEL,
  LIVE_PAGE_MESSAGE_LIMIT,
  LIVE_PAGE_SCHEME,
  LIVE_PAGE_SEED_CHANNEL,
  type LivePageMessage,
  type LivePageSeed,
  parseLivePageMessage,
} from "@codebot/contracts/live-page-bridge";
import { isDynamicRecord, isString } from "@codebot/contracts/runtime-values";
import { createCodeBotLogger, toLogValue } from "@codebot/logging";
import { Deferred, Effect, Exit } from "effect";
import {
  app,
  type BrowserWindow,
  type Certificate,
  type DownloadItem,
  type Event as ElectronEvent,
  session as electronSession,
  type Input,
  type IpcMainEvent,
  type Rectangle,
  type Session,
  type WebContents,
  WebContentsView,
} from "electron";
import type { LivePageAccount, LivePageLocalKeys } from "./live-page-local-keys";
import { livePageRequestKind, reachesPublicNetwork } from "./live-page-network";
import { type LiveAppPage, type LiveDocPage, LivePagesError, type LiveStorage } from "./live-page-types";

const logger = createCodeBotLogger("live-page-host");

const APP_SCRIPT_TIMEOUT = "8 seconds";
const DOC_SCRIPT_TIMEOUT = "12 seconds";
const READY_TIMEOUT = "15 seconds";
const GESTURE_MS = 1_000;
const DOWNLOAD_GESTURE_MS = 5_000;
const MAX_DOWNLOAD_BYTES = 500_000_000;
const MAX_UI_STATE_CHARS = 2_000_000;
const GESTURE_INPUTS: ReadonlySet<string> = new Set(["mouseDown", "mouseUp", "keyDown", "rawKeyDown", "gestureTap"]);
const EXTERNAL_PROTOCOLS: ReadonlySet<string> = new Set(["http:", "https:", "mailto:"]);
const FRAME_PROTOCOLS: ReadonlySet<string> = new Set(["http:", "https:", "about:", "data:", "blob:"]);
const APP_POLICY = "webrtc 'block'";
const DOC_POLICY =
  "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src * data: blob:; connect-src 'none'; object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'";
const DOC_FILES: ReadonlyMap<string, { name: string; type: string }> = new Map([
  ["/live-editor.js", { name: "live-editor.js", type: "text/javascript; charset=utf-8" }],
  ["/live-editor.css", { name: "live-editor.css", type: "text/css; charset=utf-8" }],
]);
const DOC_PAGE = { name: "live-editor.html", type: "text/html; charset=utf-8" };

export interface LivePageHostOptions {
  getWindow: () => BrowserWindow | null;
  preloadPath: string;
  editorPath: string;
  localKeys: LivePageLocalKeys;
  openExternal: (url: string) => Promise<void>;
  forwardShortcut: (window: BrowserWindow, input: Input) => boolean;
}

export type LivePageWindowLoss = "hidden" | "gone";

export interface LiveAppPageEvents {
  storageChanged(storage: LiveStorage): void;
  idle(): void;
  reloadRequested(): void;
  crashed(): void;
  tooLarge(): void;
}

export interface LiveDocPageEvents {
  saved(text: string): void;
  crashed(): void;
  tooLarge(): void;
}

export interface LivePageHandle<Page> {
  page: Page;
  close(): void;
}

interface PageLoad {
  number: number;
  html: string | null;
  seed: LivePageSeed;
  served: boolean;
  seeded: boolean;
}

interface PageContent {
  message(message: LivePageMessage): void;
  reloadRequested(): void;
  crashed(): void;
  file(path: string): { name: string; type: string } | null;
  policy: string;
}

function parseLivePageStorage(json: unknown): LiveStorage | null {
  if (!isString(json) || json.length > LIVE_PAGE_MESSAGE_LIMIT) return null;
  let value: unknown;
  try {
    value = JSON.parse(json);
  } catch {
    return null;
  }
  if (!isDynamicRecord(value) || Array.isArray(value)) return null;
  const storage = new Map<string, string>();
  for (const [key, item] of Object.entries(value)) {
    if (!isString(item)) return null;
    storage.set(key, item);
  }
  return storage;
}

function storageJson(storage: LiveStorage): string {
  return JSON.stringify(Object.fromEntries(storage));
}

function scriptValue(text: string): string {
  return `JSON.parse(${JSON.stringify(text)})`;
}

class LivePageView {
  readonly view: WebContentsView;
  readonly contents: WebContents;
  readonly #session: Session;
  readonly #options: LivePageHostOptions;
  readonly #content: PageContent;
  readonly #origin = `${LIVE_PAGE_SCHEME}://${randomBytes(24).toString("hex")}`;
  #load: PageLoad | null = null;
  #link: { url: string; at: number } | null = null;
  #gestureAt = 0;
  #gestureUsed = true;
  #downloading = false;
  #closed = false;

  constructor(options: LivePageHostOptions, content: PageContent) {
    this.#options = options;
    this.#content = content;
    this.#session = electronSession.fromPartition(`codebot-live-${randomBytes(16).toString("hex")}`, { cache: false });
    this.#configureSession();
    this.view = new WebContentsView({
      webPreferences: {
        session: this.#session,
        preload: options.preloadPath,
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
        devTools: false,
        safeDialogs: true,
        autoplayPolicy: "document-user-activation-required",
      },
    });
    this.view.setBackgroundColor("#ffffff");
    this.view.setVisible(false);
    this.contents = this.view.webContents;
    this.#guard(this.contents);
    app.on("select-client-certificate", this.#refuseCertificate);
  }

  get closed(): boolean {
    return this.#closed;
  }

  load(html: string | null, seed: LivePageSeed): void {
    if (this.#closed || this.contents.isDestroyed()) return;
    const number = (this.#load?.number ?? 0) + 1;
    this.#load = { number, html, seed, served: false, seeded: false };
    void this.contents.loadURL(`${this.#origin}/${number}`).catch((error: unknown) => {
      if (this.#load?.number === number && !this.#closed)
        logger.warn("A live page did not load.", { cause: toLogValue(error) });
    });
  }

  run(code: string, timeout: "8 seconds" | "12 seconds" = APP_SCRIPT_TIMEOUT): Effect.Effect<unknown> {
    return Effect.suspend(() => {
      const load = this.#load;
      if (this.#closed || this.contents.isDestroyed() || !this.#showsLoad()) return Effect.succeed(null);
      return Effect.tryPromise(() => this.contents.mainFrame.executeJavaScript(code)).pipe(
        Effect.map((result: unknown) => (this.#load === load ? result : null)),
        Effect.timeoutOption(timeout),
        Effect.map((result) => (result._tag === "Some" ? result.value : null)),
        Effect.catch(() => Effect.succeed(null)),
      );
    });
  }

  close(): void {
    if (this.#closed) return;
    this.#closed = true;
    this.#load = null;
    app.off("select-client-certificate", this.#refuseCertificate);
    const contents = this.contents;
    if (!contents.isDestroyed()) contents.close({ waitForBeforeUnload: false });
    this.#session.protocol.unhandle(LIVE_PAGE_SCHEME);
    void this.#session.clearData().catch(() => undefined);
  }

  readonly #refuseCertificate = (
    event: ElectronEvent,
    contents: WebContents | null,
    _url: string,
    _list: Certificate[],
    callback: (certificate?: Certificate) => void,
  ) => {
    if (contents !== this.contents) return;
    event.preventDefault();
    callback();
  };

  #showsLoad(): boolean {
    const load = this.#load;
    return load?.seeded === true && this.#isCurrentAddress(this.contents.mainFrame.url);
  }

  #isCurrentAddress(address: string): boolean {
    if (!this.#load || !URL.canParse(address)) return false;
    const url = new URL(address);
    return url.protocol === `${LIVE_PAGE_SCHEME}:` && `${LIVE_PAGE_SCHEME}://${url.host}` === this.#origin;
  }

  #isLoadAddress(address: string): boolean {
    return (
      this.#load !== null && this.#isCurrentAddress(address) && new URL(address).pathname === `/${this.#load.number}`
    );
  }

  #configureSession(): void {
    const target = this.#session;
    target.setPermissionRequestHandler((_contents, _permission, callback) => callback(false));
    target.setPermissionCheckHandler(() => false);
    target.setDevicePermissionHandler(() => false);
    target.webRequest.onBeforeRequest((details, callback) => {
      void this.#allowsRequest(details.url, details.resourceType).then(
        (allowed) => callback({ cancel: !allowed }),
        () => callback({ cancel: true }),
      );
    });
    target.protocol.handle(LIVE_PAGE_SCHEME, (request) => this.#respond(request));
    target.on("will-download", (event, item) => {
      if (!this.#allowsDownload(item)) event.preventDefault();
    });
  }

  async #allowsRequest(address: string, resourceType: string): Promise<boolean> {
    if (this.#closed) return false;
    if (resourceType === "mainFrame") return this.#isCurrentAddress(address);
    if (this.#isCurrentAddress(address)) return this.#content.file(new URL(address).pathname) !== null;
    const kind = livePageRequestKind(address);
    if (kind !== "network") return kind === "inline";
    return reachesPublicNetwork(address, async (hostname) => {
      const { endpoints } = await this.#session.resolveHost(hostname);
      return endpoints.map((endpoint) => endpoint.address);
    });
  }

  async #respond(request: Request): Promise<Response> {
    const load = this.#load;
    if (this.#closed || !load || request.method !== "GET" || !this.#isCurrentAddress(request.url))
      return new Response("Not found", { status: 404 });
    if (this.#isLoadAddress(request.url)) {
      if (load.served) {
        this.#content.reloadRequested();
        return new Response(null, { status: 204 });
      }
      load.served = true;
      if (load.html !== null) return this.#response(Buffer.from(load.html, "utf8"), DOC_PAGE.type);
      return this.#fileResponse(DOC_PAGE);
    }
    const file = this.#content.file(new URL(request.url).pathname);
    return file ? this.#fileResponse(file) : new Response(null, { status: 204 });
  }

  async #fileResponse(file: { name: string; type: string }): Promise<Response> {
    return this.#response(await readFile(join(this.#options.editorPath, file.name)), file.type);
  }

  #response(body: Buffer, type: string): Response {
    return new Response(new Uint8Array(body), {
      headers: {
        "Content-Type": type,
        "Cache-Control": "no-store",
        "Content-Security-Policy": this.#content.policy,
        "Referrer-Policy": "no-referrer",
        "X-Content-Type-Options": "nosniff",
        "X-Frame-Options": "DENY",
      },
    });
  }

  #guard(contents: WebContents): void {
    contents.setWebRTCIPHandlingPolicy("disable_non_proxied_udp");
    contents.setWindowOpenHandler(({ url }) => {
      if (this.#takeGesture()) this.#openExternal(url);
      return { action: "deny" };
    });
    contents.on("will-frame-navigate", (event) => {
      if (event.isSameDocument) return;
      if (!event.isMainFrame) {
        if (!URL.canParse(event.url) || !FRAME_PROTOCOLS.has(new URL(event.url).protocol)) event.preventDefault();
        return;
      }
      event.preventDefault();
      this.#leave(event.url);
    });
    contents.on("will-redirect", (event) => {
      if (event.isMainFrame) event.preventDefault();
    });
    contents.on("did-navigate", () => contents.navigationHistory.clear());
    contents.on("will-attach-webview", (event) => event.preventDefault());
    contents.on("will-prevent-unload", (event) => event.preventDefault());
    contents.on("login", (event, _details, _info, callback) => {
      event.preventDefault();
      callback();
    });
    contents.on("input-event", (_event, input) => {
      if (!GESTURE_INPUTS.has(input.type)) return;
      this.#gestureAt = Date.now();
      this.#gestureUsed = false;
    });
    contents.on("before-input-event", (event, input) => {
      const window = this.#options.getWindow();
      if (window && this.#options.forwardShortcut(window, input)) event.preventDefault();
    });
    contents.on("render-process-gone", (_event, details) => {
      if (this.#closed || details.reason === "clean-exit") return;
      logger.warn("A live page stopped.", { reason: details.reason });
      this.#content.crashed();
    });
    contents.ipc.on(LIVE_PAGE_SEED_CHANNEL, (event) => {
      event.returnValue = this.#takeSeed(event);
    });
    contents.ipc.on(LIVE_PAGE_LINK_CHANNEL, (event, address: unknown) => {
      event.returnValue = null;
      if (!this.#isPage(event) || !isString(address) || address.length > LIVE_PAGE_LINK_LIMIT) return;
      this.#link = { url: address, at: Date.now() };
    });
    contents.ipc.on(LIVE_PAGE_MESSAGE_CHANNEL, (event, value: unknown) => {
      if (!this.#isPage(event) || !this.#load?.seeded) return;
      const message = parseLivePageMessage(value);
      if (message) this.#content.message(message);
    });
  }

  #isPage(event: IpcMainEvent): boolean {
    const frame = event.senderFrame;
    return (
      !this.#closed &&
      event.sender === this.contents &&
      frame !== null &&
      frame === this.contents.mainFrame &&
      this.#isCurrentAddress(frame.url)
    );
  }

  #takeSeed(event: IpcMainEvent): LivePageSeed | null {
    const load = this.#load;
    if (
      !load ||
      load.seeded ||
      !load.served ||
      !this.#isPage(event) ||
      !this.#isLoadAddress(event.senderFrame?.url ?? "")
    )
      return null;
    load.seeded = true;
    return load.seed;
  }

  #leave(address: string): void {
    const current = this.contents.mainFrame.url.split("#")[0];
    if (address.split("#")[0] === current) {
      this.#content.reloadRequested();
      return;
    }
    const link = this.#link;
    this.#link = null;
    if (!link || link.url !== address || Date.now() - link.at > GESTURE_MS || !this.#takeGesture()) return;
    this.#openExternal(address);
  }

  #takeGesture(): boolean {
    if (this.#gestureUsed || Date.now() - this.#gestureAt > GESTURE_MS) return false;
    this.#gestureUsed = true;
    return true;
  }

  #openExternal(address: string): void {
    if (address.length > LIVE_PAGE_LINK_LIMIT || !URL.canParse(address)) return;
    const url = new URL(address);
    if (!EXTERNAL_PROTOCOLS.has(url.protocol)) return;
    this.#options
      .openExternal(url.href)
      .catch((error: unknown) => logger.warn("A live page link did not open.", { cause: toLogValue(error) }));
  }

  #allowsDownload(item: DownloadItem): boolean {
    const recent = Date.now() - this.#gestureAt <= DOWNLOAD_GESTURE_MS;
    if (this.#closed || this.#downloading || !recent || item.getTotalBytes() > MAX_DOWNLOAD_BYTES) return false;
    if (livePageRequestKind(item.getURL()) === "other") return false;
    const name = basename(item.getFilename())
      .replace(/[^a-zA-Z0-9._ -]/g, "_")
      .replace(/^\.+/, "");
    this.#downloading = true;
    item.setSaveDialogOptions({ defaultPath: join(app.getPath("downloads"), name || "download") });
    item.on("updated", () => {
      if (item.getReceivedBytes() > MAX_DOWNLOAD_BYTES) item.cancel();
    });
    item.once("done", () => {
      this.#downloading = false;
    });
    return true;
  }
}

function appPage(view: LivePageView, localValues: () => LiveStorage): LiveAppPage {
  const dump = view
    .run(
      "(() => { const d = window.__cloudsyncDump ? window.__cloudsyncDump() : null; return d === null ? null : JSON.stringify(d); })()",
    )
    .pipe(Effect.map(parseLivePageStorage));
  return {
    load({ html, storage, restore }) {
      view.load(html, {
        kind: "app",
        storage: storageJson(storage),
        local: storageJson(localValues()),
        restore,
      });
    },
    dump: () => dump,
    editing: () =>
      view
        .run("!!(window.__cloudsyncEditing && window.__cloudsyncEditing())")
        .pipe(Effect.map((result) => result === true)),
    tryLive: (next, previous) =>
      Effect.suspend(() =>
        view.run(
          `window.__cloudsyncTryLive ? window.__cloudsyncTryLive(${scriptValue(storageJson(next))}, ${scriptValue(storageJson(previous))}) : "reload"`,
        ),
      ).pipe(Effect.map((result) => (result === "live" || result === "changed" ? result : "reload"))),
    uiState: () =>
      Effect.suspend(() =>
        view.run("window.__cloudsyncUIState ? JSON.stringify(window.__cloudsyncUIState()) : null"),
      ).pipe(Effect.map(validUiState)),
  };
}

function isJsonRecord(value: unknown): boolean {
  return isDynamicRecord(value) && !Array.isArray(value);
}

function validUiState(value: unknown): string | null {
  if (!isString(value) || value.length >= MAX_UI_STATE_CHARS) return null;
  try {
    return isJsonRecord(JSON.parse(value)) ? value : null;
  } catch {
    return null;
  }
}

function docFailure(message: string): LivePagesError {
  return new LivePagesError({ reason: "unexpected", cause: new Error(message) });
}

function docPage(view: LivePageView, ready: Deferred.Deferred<void>): LiveDocPage {
  let opened = false;
  const script = (code: string) => view.run(`(() => { try { ${code} } catch { return null; } })()`, DOC_SCRIPT_TIMEOUT);
  const checked = (code: string) =>
    script(
      `const bridge = webkit.messageHandlers.live; const send = bridge.postMessage; let ok = true; bridge.postMessage = (message) => { if (message && message.type === "error") ok = false; send(message); }; try { ${code} } finally { bridge.postMessage = send; } return ok;`,
    );
  const requireDone = (failure: string) => (result: unknown) =>
    result === true ? Effect.void : Effect.fail(docFailure(failure));
  return {
    load: ({ text, editable, title }) =>
      Effect.gen(function* () {
        if (!opened) {
          opened = true;
          view.load(null, { kind: "doc" });
        }
        yield* Deferred.await(ready).pipe(
          Effect.timeoutOrElse({
            duration: READY_TIMEOUT,
            orElse: () => Effect.fail(docFailure("The document editor did not start.")),
          }),
        );
        const result = yield* checked(
          `live.load(${JSON.stringify(text)}, ${JSON.stringify(editable)}, ${JSON.stringify(title)}); live.serialize();`,
        );
        yield* requireDone("The document editor did not load the document.")(result);
      }),
    remote: (text) =>
      checked(`live.remote(${JSON.stringify(text)});`).pipe(
        Effect.flatMap(requireDone("The document editor did not merge the change.")),
      ),
    serialize: () =>
      script("return live.serialize();").pipe(
        Effect.map((text) => (isString(text) && text.length <= LIVE_PAGE_MESSAGE_LIMIT ? text : null)),
      ),
  };
}

export class LivePageHost {
  readonly #options: LivePageHostOptions;
  readonly #followed = new WeakSet<BrowserWindow>();
  #current: LivePageView | null = null;
  #window: BrowserWindow | null = null;
  #bounds: LivePageBounds | null = null;
  #disposed = false;
  #windowListener: ((reason: LivePageWindowLoss) => void) | null = null;

  constructor(options: LivePageHostOptions) {
    this.#options = options;
  }

  openApp(account: LivePageAccount, path: string, events: LiveAppPageEvents): LivePageHandle<LiveAppPage> | null {
    const { localKeys } = this.#options;
    return this.#open(
      {
        policy: APP_POLICY,
        file: () => null,
        reloadRequested: () => events.reloadRequested(),
        crashed: () => events.crashed(),
        message({ type, text }) {
          if (type === "storage") {
            const storage = parseLivePageStorage(text);
            if (storage) events.storageChanged(storage);
            else events.tooLarge();
          } else if (type === "idle") events.idle();
          else if (type === "too-large") events.tooLarge();
          else if (type === "local") {
            const values = parseLivePageStorage(text);
            if (values) localKeys.save(account, path, values);
          }
        },
      },
      (view) => appPage(view, () => localKeys.read(account, path)),
    );
  }

  openDoc(events: LiveDocPageEvents): LivePageHandle<LiveDocPage> | null {
    const ready = Deferred.makeUnsafe<void>();
    return this.#open(
      {
        policy: DOC_POLICY,
        file: (path) => DOC_FILES.get(path) ?? null,
        reloadRequested: () => undefined,
        crashed: () => events.crashed(),
        message({ type, text }) {
          if (type === "ready") Deferred.doneUnsafe(ready, Exit.void);
          else if (type === "save") events.saved(text);
          else if (type === "too-large") events.tooLarge();
          else if (type === "error") logger.warn("The document editor reported an error.", { length: text.length });
        },
      },
      (view) => docPage(view, ready),
    );
  }

  onWindowUnavailable(listener: (reason: LivePageWindowLoss) => void): void {
    this.#windowListener = listener;
  }

  place(bounds: LivePageBounds | null): void {
    this.#bounds = bounds;
    this.#sync();
  }

  dispose(): void {
    this.#disposed = true;
    this.#bounds = null;
    this.#drop(this.#current);
  }

  #open<Page>(content: PageContent, page: (view: LivePageView) => Page): LivePageHandle<Page> | null {
    const window = this.#options.getWindow();
    if (this.#disposed || !window || window.isDestroyed()) return null;
    this.#drop(this.#current);
    this.#follow(window);
    const view = new LivePageView(this.#options, content);
    window.contentView.addChildView(view.view);
    this.#current = view;
    this.#window = window;
    this.#sync();
    return { page: page(view), close: () => this.#drop(view) };
  }

  #drop(view: LivePageView | null): void {
    if (!view || view.closed) return;
    const window = this.#window;
    if (this.#current === view) {
      this.#current = null;
      this.#window = null;
    }
    if (window && !window.isDestroyed()) {
      if (!view.contents.isDestroyed() && view.contents.isFocused()) window.webContents.focus();
      window.contentView.removeChildView(view.view);
    }
    view.close();
  }

  #follow(window: BrowserWindow): void {
    if (this.#followed.has(window)) return;
    this.#followed.add(window);
    const gone = () => {
      if (this.#window !== window) return;
      this.place(null);
      this.#windowListener?.("gone");
    };
    window.webContents.on("did-start-navigation", (details) => {
      if (details.isMainFrame && !details.isSameDocument) gone();
    });
    window.webContents.on("render-process-gone", gone);
    window.on("close", () => {
      if (this.#window === window) this.#windowListener?.("hidden");
    });
    window.on("closed", gone);
    window.on("hide", () => {
      this.#sync();
      if (this.#window === window) this.#windowListener?.("hidden");
    });
    window.on("show", () => this.#sync());
    window.on("resize", () => this.#sync());
  }

  #sync(): void {
    const { view, contents } = this.#current ?? {};
    const window = this.#window;
    if (!view || !contents || contents.isDestroyed()) return;
    const bounds = window && !window.isDestroyed() && window.isVisible() ? placedBounds(window, this.#bounds) : null;
    if (!window || !bounds) {
      if (window && !window.isDestroyed() && contents.isFocused()) window.webContents.focus();
      view.setVisible(false);
      return;
    }
    view.setBounds(bounds);
    if (view.getVisible()) return;
    window.contentView.addChildView(view);
    view.setVisible(true);
  }
}

function placedBounds(window: BrowserWindow, bounds: LivePageBounds | null): Rectangle | null {
  if (!bounds) return null;
  const zoom = window.webContents.getZoomFactor();
  const content = window.getContentBounds();
  const x = Math.max(0, Math.round(bounds.x * zoom));
  const y = Math.max(0, Math.round(bounds.y * zoom));
  const right = Math.min(content.width, Math.round((bounds.x + bounds.width) * zoom));
  const bottom = Math.min(content.height, Math.round((bounds.y + bounds.height) * zoom));
  return right > x && bottom > y ? { x, y, width: right - x, height: bottom - y } : null;
}
