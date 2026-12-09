// Page operations of a tab whose page lives in the Rust browser host's Chrome (`CODEBOT_RUST_BROWSER` plus
// `CODEBOT_RUST_BROWSER_PAGES`, both off by default). `routeEngine` wraps the Electron `BrowserCdpEngine` of a tab in a
// Proxy: for a tab that has a host tab the page operations below go to `host.*`, everything else (and every tab without a
// host tab) is the unchanged Electron engine. One dispatch point, no change to the tool layer.
//
// Targets of every kind (ref, css, role, text, point), time limits, typing mode/submit, host waits and element
// screenshots go to the host. NOT covered: dialogs, secret/password fill (refused).

import { stat } from "node:fs/promises";
import type {
  BrowserActionHistoryEntry,
  BrowserDiagnosticEntry,
  BrowserJsonValue,
  BrowserSnapshot,
  BrowserTarget,
} from "@codebot/contracts/ipc";
import { isDynamicRecord } from "@codebot/contracts/runtime-values";
import { Effect } from "effect";
import type { NativeImage } from "electron";
import type { RustBrowserHost, RustBrowserTarget } from "../main/rust-bridge/browser";
import {
  BROWSER_CARD_FIELDS,
  type BrowserCardField,
  type BrowserCardFillResult,
  type BrowserCardTargets,
  CARD_FIELD_CHECK_FUNCTION,
  CARD_FIELD_DESCRIPTION_FUNCTION,
  CARD_FIELD_FINGERPRINT_FUNCTION,
  CARD_FIELD_SELECT_FUNCTION,
  CARD_SELECT_OPTION_FUNCTION,
  cardFieldAccepts,
  cardFieldText,
  parseCardFieldDescription,
} from "./browser-card-fill";
import type {
  BrowserCdpEngine,
  BrowserScreencastFrame,
  BrowserScreencastOptions,
  BrowserViewportInput,
  SnapshotContext,
  SnapshotReadResult,
} from "./browser-cdp";
import { documentIdFunctionDeclaration, documentIdsExpression, PAGE_COPY_SCRIPT } from "./browser-cdp";
import { boundSerializedSnapshot } from "./browser-cdp-snapshot";
import { type BrowserOperationError, browserCall, browserFailure, secureInputFailure } from "./browser-effects";
import {
  BrowserFillFieldsFailure,
  type BrowserFillFieldsProgress,
  FILL_FIELD_STATE_FUNCTION,
} from "./browser-fill-fields";
import { createFramePacer } from "./browser-screencast-pacing";
import {
  SECRET_BUTTON_READY_FUNCTION,
  SECRET_ENTER_VALID_FUNCTION,
  SECRET_FINGERPRINT_FUNCTION,
  SECRET_HIDDEN_PASSWORD_FUNCTION,
  SECRET_KIND_FUNCTION,
  SECRET_SCAN_FUNCTION,
  SECRET_SELECT_FUNCTION,
  SECRET_TARGET_FUNCTION,
  SECRET_WRITE_HIDDEN_FUNCTION,
} from "./browser-secret-fields";
import { BROWSER_VALUE_TOO_LARGE } from "./model-text-limit";
import type { VaultCardSecret } from "./vault-items";

/** Off by default and only meaningful with `CODEBOT_RUST_BROWSER` on. */
export function rustBrowserPagesEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_BROWSER_PAGES?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}

export type RustPageHostPort = Pick<
  RustBrowserHost,
  | "navigate"
  | "reload"
  | "back"
  | "forward"
  | "location"
  | "snapshot"
  | "challenge"
  | "click"
  | "hover"
  | "setChecked"
  | "type"
  | "press"
  | "scroll"
  | "select"
  | "drag"
  | "uploadFiles"
  | "resolveTarget"
  | "waitFor"
  | "evaluate"
  | "screenshot"
  | "pageContains"
  | "tabsClosedNote"
  | "consentStop"
  | "paneInput"
  | "selectionText"
  | "setViewport"
  | "nodeCall"
  | "cardFilled"
  | "endDocument"
  | "documentSecret"
  | "automationCall"
  | "secretGuardStart"
  | "secretGuardEnd"
  | "historyClear"
  | "httpSignInAnswer"
  | "signInCookies"
  | "cancelDownload"
  | "handleDialog"
  | "cursorWatch"
  | "viewportGet"
  | "viewportClear"
>;

/** The shared screencast of hosted tabs (src/main/rust-bridge/browser-screencast.ts implements it). */
export interface RustScreencastPort {
  subscribe(
    hostTabId: string,
    box: { quality: number; maxWidth: number; maxHeight: number },
    onFrame: (frame: { image: Uint8Array; width: number; height: number }) => void,
    onEnded?: (reason: string) => void,
  ): Promise<() => Promise<void>>;
}

/** The panel's live pane for hosted tabs (src/main/rust-bridge/browser-pane.ts implements it). */
export interface RustPaneControl {
  /** The hosted tab shown in the panel with this size (CSS pixels, display scale); `null` = none. `protectedReason`: stop the pane with this text (secret or card on the page). */
  show(
    tabId: string | null,
    geometry?: { width: number; height: number; scale: number },
    protectedReason?: string,
  ): void;
}

export interface RustPagesOptions {
  host: RustPageHostPort;
  createImage(png: Buffer): NativeImage;
  /** Present: a hosted tab is shown in the panel's live pane instead of the Electron view (`CODEBOT_RUST_BROWSER_PAGES`). */
  pane?: RustPaneControl;
  /** Present: remote viewers and previews of a hosted tab stream from the host (`startView`, `dispatchViewInput`). */
  screencast?: RustScreencastPort;
}

export interface RustPageRoute {
  host: RustPageHostPort;
  /** The host tab of this tab; undefined = not hosted (the Electron engine answers). */
  hostTabId(): string | undefined;
  /** Caller state for the challenge wait: TS `tab.documents`, `tab.secret`, `tab.httpSignIn`. */
  state(): { document: number; secret: boolean; httpSignIn: boolean };
  /** The page changed document (TS `tab.documents` bump). */
  documentChanged(): void;
  createImage(png: Buffer): NativeImage;
  /** Present: `startScreencast` of a hosted tab streams from the host. Absent: it stays on the Electron engine. */
  screencast?: RustScreencastPort;
  /** Present: dialogs and the cursor of a hosted page for remote viewers (BrowserHost keeps the state from host events). */
  viewer?: HostedViewerState;
}

/** What a remote viewer of a hosted tab sees besides frames. */
export interface HostedViewerState {
  /** The open JavaScript dialog of the page, if any. */
  dialog(): { id: string; type: "alert" | "confirm"; message: string } | undefined;
  onDialogChange(listener: () => void): () => void;
  /** CSS cursor names under the viewer's pointer (the host watches while a listener is registered). */
  onCursor(listener: (cssCursor: string) => void): () => void;
}

type ActionDispatch = () => void;

const MODIFIER_BITS: Record<string, number> = { Alt: 1, Control: 2, Meta: 4, Shift: 8 };

export function modifierMask(modifiers: readonly string[] | undefined): number {
  let mask = 0;
  for (const modifier of modifiers ?? []) mask |= MODIFIER_BITS[modifier] ?? 0;
  return mask;
}

function checkDeadline(deadline: number | undefined): void {
  if (deadline !== undefined && Date.now() >= deadline) throw new Error("Browser wait condition timed out.");
}

/** The time limit of a host action: what is left of the TS operation deadline (the host default applies without one). */
export function timeoutOf(deadline: number | undefined): { timeoutMs?: number } {
  return deadline === undefined ? {} : { timeoutMs: Math.max(1, deadline - Date.now()) };
}

function waitState(state: string | undefined): "load" | "domcontentloaded" | "dom-quiet" | undefined {
  if (state === undefined || state === "") return undefined;
  if (state === "load" || state === "domcontentloaded" || state === "dom-quiet") return state;
  throw new Error(`Unknown wait state: ${state}.`);
}

/** The TS upload limits (`BrowserCdpEngine.uploadFiles`): 1 to 10 paths, 64 KB of arguments. */
function checkUploadPaths(paths: string[]): string[] {
  if (paths.length === 0 || paths.length > 10) throw new Error("Upload requires between 1 and 10 files.");
  if (Buffer.byteLength(JSON.stringify(paths)) > 64 * 1024) throw new Error("Upload path arguments exceed 64 KB.");
  return paths;
}

/**
 * What the TS engine does at the end of `snapshot`: the whole serialized snapshot stays within 128 KiB
 * (`boundSerializedSnapshot`: the host bounds only its own part, and title, address, diagnostics and actions are added
 * here), then a filled card or typed secret is hidden in every string (`CardValueScrub.snapshot`: title, address,
 * diagnostics and actions included), and the result is bounded again (the hidden forms can be longer).
 */
export function scrubbedSnapshot(snapshot: BrowserSnapshot, scrub: (text: string) => string): BrowserSnapshot {
  boundSerializedSnapshot(snapshot);
  let changed = false;
  const scrubbed: BrowserSnapshot = JSON.parse(JSON.stringify(snapshot), (_key, value: unknown) => {
    if (typeof value !== "string") return value;
    const text = scrub(value);
    if (text !== value) changed = true;
    return text;
  });
  if (!changed) return snapshot;
  boundSerializedSnapshot(scrubbed);
  return scrubbed;
}

export function routeEngine(inner: BrowserCdpEngine, route: RustPageRoute): BrowserCdpEngine {
  /** One host call. A host that no longer knows the tab explains why (limit, idle close) with its own text. */
  // A typed secret registered with the host (`documentSecret`) must be known there before any later host read.
  let hidden: Promise<unknown> = Promise.resolve();
  const call = <A>(run: (tabId: string) => Promise<A>): Effect.Effect<A, BrowserOperationError> =>
    browserCall(async () => {
      const tabId = route.hostTabId();
      if (tabId === undefined) throw new Error("Browser tab was closed.");
      await hidden;
      try {
        return await run(tabId);
      } catch (error) {
        const note = await route.host.tabsClosedNote(tabId).catch(() => null);
        if (note?.message) throw new Error(note.message);
        throw error;
      }
    });
  const action = (
    deadline: number | undefined,
    markDispatched: ActionDispatch | undefined,
    run: (tabId: string) => Promise<unknown>,
  ): Effect.Effect<void, BrowserOperationError> =>
    Effect.gen(function* () {
      yield* Effect.try({ try: () => checkDeadline(deadline), catch: browserFailure });
      markDispatched?.();
      yield* call(run);
    });
  const fail = (error: unknown) => Effect.fail(browserFailure(error));
  /** TS `#identifyUploadTargetEffect`: the random id of the input's document and `documentId:backendNodeId`. */
  const uploadDocumentIds = new Set<string>();
  const uploadAssignment = async (tabId: string, target: BrowserTarget) => {
    const resolved = await route.host.resolveTarget(tabId, target);
    if (resolved.backendNodeId === null) throw new Error("Unable to identify the upload document.");
    const { value } = await route.host.nodeCall(tabId, target, documentIdFunctionDeclaration());
    if (typeof value !== "string") throw new Error("Unable to identify the upload document.");
    uploadDocumentIds.add(value);
    return { inputId: `${value}:${resolved.backendNodeId}`, documentId: value };
  };
  // The host runs every request in its own task: input of a viewer goes one call at a time, in order.
  let inputChain: Promise<unknown> = Promise.resolve();
  const inOrder = <A>(run: () => Promise<A>): Promise<A> => {
    const next = inputChain.then(run, run);
    inputChain = next.catch(() => undefined);
    return next;
  };

  const overrides = {
    snapshot: (context: SnapshotContext): Effect.Effect<SnapshotReadResult, BrowserOperationError> =>
      call(async (tabId) => {
        const page = await route.host.snapshot(tabId, true, { settle: true, timeoutMs: 10_000 });
        const where = await route.host.location(tabId);
        const state = route.state();
        // The host runs the TS challenge wait loop itself; TS then sees no challenge to wait for.
        const checked = state.secret
          ? null
          : await route.host.challenge(tabId, {
              wait: true,
              document: state.document,
              remainingMs: Math.max(0, context.deadline - Date.now()),
              secret: state.secret,
              httpSignIn: state.httpSignIn,
            });
        const snapshot: BrowserSnapshot = {
          tabId: context.tabId,
          revision: context.revision,
          title: where.title.slice(0, 500),
          url: where.url,
          loading: false,
          viewport: context.environment.viewport,
          text: page.text,
          elements: page.elements.map((element) => ({ ...element, bounds: null })),
          truncated: page.truncated,
          focus: null,
          diagnostics: context.diagnostics satisfies BrowserDiagnosticEntry[],
          actions: context.actions satisfies BrowserActionHistoryEntry[],
          ...(checked?.challenge ? { challenge: checked.challenge } : {}),
        };
        const recommendImage = page.hasVisualSurface && page.elements.length === 0;
        return {
          snapshot: scrubbedSnapshot(snapshot, (text) => inner.scrubText(text)),
          recommendImage,
          imageReason: recommendImage ? "The page is mostly drawn, not text." : "",
          challenge: null,
        };
      }),

    pageStatus: () =>
      call(async (tabId) => {
        const where = await route.host.location(tabId);
        // TS `pageStatus`: a filled card or typed secret in the title or address is hidden.
        return {
          title: inner.scrubText(where.title.slice(0, 500)),
          url: inner.scrubText(where.url),
          loading: false,
          focus: null,
        };
      }),

    pageAnswers: () =>
      Effect.promise(async () => {
        const tabId = route.hostTabId();
        if (tabId === undefined) return false;
        return route.host.location(tabId).then(
          () => true,
          () => false,
        );
      }),

    navigate: (url: string) =>
      call(async (tabId) => {
        await route.host.navigate(tabId, url);
        route.documentChanged();
      }),

    click: (
      target: BrowserTarget,
      options: {
        button?: "left" | "middle" | "right" | undefined;
        clickCount?: number | undefined;
        modifiers?: string[] | undefined;
      },
      deadline?: number,
      markDispatched?: ActionDispatch,
    ) =>
      Effect.suspend(() => {
        const extra = {
          ...(options.button ? { button: options.button } : {}),
          ...(options.clickCount ? { clickCount: options.clickCount } : {}),
          ...(options.modifiers?.length ? { modifiers: modifierMask(options.modifiers) } : {}),
        };
        return action(deadline, markDispatched, (tabId) =>
          route.host.click(
            tabId,
            target.kind === "point" ? { x: target.x, y: target.y, ...extra } : { target: target },
            { ...extra, ...timeoutOf(deadline) },
          ),
        );
      }),

    hover: (target: BrowserTarget, deadline?: number, markDispatched?: ActionDispatch) =>
      action(deadline, markDispatched, (tabId) => route.host.hover(tabId, target, timeoutOf(deadline))),

    type: (
      target: BrowserTarget | undefined,
      text: string,
      options: { mode?: "replace" | "append" | undefined; submit?: boolean } = {},
      deadline?: number,
      markDispatched?: ActionDispatch,
    ) =>
      action(deadline, markDispatched, (tabId) =>
        route.host.type(tabId, text, {
          ...(target === undefined ? {} : { target }),
          mode: options.mode ?? "replace",
          ...(options.submit === true ? { submit: true } : {}),
          ...timeoutOf(deadline),
        }),
      ),

    press: (key: string, target: BrowserTarget | undefined, deadline?: number, markDispatched?: ActionDispatch) =>
      action(deadline, markDispatched, (tabId) => route.host.press(tabId, key, target, timeoutOf(deadline))),

    scroll: (
      target: BrowserTarget | undefined,
      deltaX: number,
      deltaY: number,
      deadline?: number,
      markDispatched?: ActionDispatch,
    ) =>
      action(deadline, markDispatched, (tabId) =>
        route.host.scroll(
          tabId,
          target === undefined
            ? { dx: deltaX, dy: deltaY }
            : target.kind === "point"
              ? { dx: deltaX, dy: deltaY, x: target.x, y: target.y }
              : { target, dx: deltaX, dy: deltaY },
          timeoutOf(deadline),
        ),
      ),

    selectOption: (target: BrowserTarget, values: string[], deadline?: number, markDispatched?: ActionDispatch) =>
      action(deadline, markDispatched, (tabId) => route.host.select(tabId, target, values, timeoutOf(deadline))),

    setChecked: (target: BrowserTarget, checked: boolean, deadline?: number, markDispatched?: ActionDispatch) =>
      action(deadline, markDispatched, (tabId) => route.host.setChecked(tabId, target, checked, timeoutOf(deadline))),

    drag: (source: BrowserTarget, target: BrowserTarget, deadline?: number, markDispatched?: ActionDispatch) =>
      action(deadline, markDispatched, (tabId) => route.host.drag(tabId, source, target, timeoutOf(deadline))),

    resolveUploadTarget: (target: BrowserTarget) => call((tabId) => uploadAssignment(tabId, target)),

    uploadFiles: (
      target: BrowserTarget,
      paths: string[],
      onResolved: (resolved: { inputId: string; documentId: string }) => void,
      deadline?: number,
      markDispatched?: ActionDispatch,
    ) =>
      Effect.gen(function* () {
        const checked = yield* Effect.try({ try: () => checkUploadPaths(paths), catch: browserFailure });
        yield* browserCall(async () => {
          for (const path of checked) {
            const info = await stat(path).catch(() => null);
            if (!info?.isFile()) throw new Error(`Upload file does not exist or is not a regular file: ${path}`);
          }
        });
        let assignment: { inputId: string; documentId: string } | undefined;
        yield* action(deadline, markDispatched, async (tabId) => {
          assignment = await uploadAssignment(tabId, target);
          onResolved(assignment);
          await route.host.uploadFiles(tabId, target, paths, timeoutOf(deadline));
        });
        if (assignment === undefined) return yield* fail(new Error("Unable to identify the upload document."));
        return assignment;
      }),

    documentIds: () =>
      call(async (tabId) => {
        if (uploadDocumentIds.size === 0) return new Set<string>();
        // The ids live in the page's automation world (like `nodeCall`), so the scan runs there on the root element.
        const { value } = await route.host.nodeCall(
          tabId,
          { kind: "css", selector: "html" },
          `function() { return ${documentIdsExpression([...uploadDocumentIds])}; }`,
        );
        const payload = isDynamicRecord(value) ? value : undefined;
        const ids = payload?.ids;
        if (!Array.isArray(ids) || typeof payload?.complete !== "boolean")
          throw new Error("Browser documents returned invalid identities.");
        const found = new Set(ids.filter((id): id is string => typeof id === "string"));
        if (!payload.complete) return new Set(uploadDocumentIds);
        for (const id of uploadDocumentIds) if (!found.has(id)) uploadDocumentIds.delete(id);
        return found;
      }),
    hasUploadDocuments: () => uploadDocumentIds.size > 0,

    evaluate: (
      expression: string,
      awaitPromise = true,
      timeoutMs = 10_000,
      undefinedAsNull = false,
      maxBytes = 64 * 1024,
    ): Effect.Effect<BrowserJsonValue, BrowserOperationError> =>
      call(async (tabId) => {
        // The host does what `BrowserCdpEngine.evaluate` does (options, size limit, failure texts).
        const { value } = await route.host.evaluate(tabId, expression, {
          awaitPromise,
          timeoutMs,
          undefinedAsNull,
          maxBytes,
          overflowNote: BROWSER_VALUE_TOO_LARGE,
        });
        const json: BrowserJsonValue = value === undefined ? null : JSON.parse(JSON.stringify(value));
        return json;
      }),

    screenshot: (target?: BrowserTarget, deadline?: number) =>
      call(async (tabId) => {
        const { data } = await route.host.screenshot(tabId, {
          format: "png",
          ...(target === undefined ? {} : { target }),
          ...timeoutOf(deadline),
        });
        return route.createImage(Buffer.from(data, "base64"));
      }),

    waitFor: (
      condition: {
        target?: BrowserTarget | undefined;
        text?: string | undefined;
        url?: string | undefined;
        state?: string | undefined;
      },
      timeoutMs = 30_000,
    ) =>
      call(async (tabId) => {
        if (inner.revealsCardValue(condition.text, condition.url))
          throw new Error("A wait cannot name a filled card value.");
        const state = waitState(condition.state);
        await route.host.waitFor(
          tabId,
          {
            ...(condition.target === undefined ? {} : { target: condition.target }),
            ...(condition.text ? { text: condition.text } : {}),
            ...(condition.url ? { url: condition.url } : {}),
            ...(state === undefined ? {} : { state }),
          },
          timeoutMs,
        );
      }),

    ...(route.screencast ? { startScreencast: screencastOverride(route.screencast, call, route.host) } : {}),

    // Remote viewers: dialogs (answered by a person through the host) and the cursor shape under their pointer.
    ...(route.viewer ? viewerOverrides(route.viewer, call, route.host) : {}),

    // Input of a person (remote viewer, preview) reaches the page through the host's pane input.
    dispatchViewportInput: (input: BrowserViewportInput) =>
      call((tabId) => inOrder(() => route.host.paneInput(tabId, input))).pipe(Effect.asVoid),
    viewportSelectionText: (max: number) => call(async (tabId) => (await route.host.selectionText(tabId, max)).text),
    releaseViewButton: () => undefined,
    viewPress: () => null,

    // Card fill: the same rules and page functions as the Electron engine (browser-card-fill.ts), run through the host.
    fillCard: (targets: BrowserCardTargets, card: VaultCardSecret, policy: CardFillPolicy, deadline: number) =>
      call((tabId) => fillHostedCard(tabId, route, inner, targets, card, policy, deadline)),
    fillFields: (
      revision: number,
      fields: readonly { ref: string; text: string }[],
      deadline: number,
      progress: BrowserFillFieldsProgress,
      checkPolicy: () => void,
    ) => call((tabId) => fillHostedFields(tabId, route, revision, fields, deadline, progress, checkPolicy)),

    // Secure authentication (typed passwords and codes): the same page functions and checks as the Electron engine, steps through the host.
    prepareSecret: (
      targets: BrowserTarget[],
      submission: "on_input" | "enter" | "click",
      submitTarget: BrowserTarget | undefined,
      singlePassword: boolean,
    ) =>
      call((tabId) =>
        prepareHostedSecret(tabId, route, inner, targets, submission, submitTarget, singlePassword, (pending) => {
          hidden = pending.catch(() => undefined);
        }),
      ),

    // The host navigation and actions already wait for the page; nothing is left loading or highlighted.
    settle: () => Effect.void,
    stopLoading: () => Effect.void,
    highlight: () => Effect.void,
    hideHighlight: () => Effect.void,
    cancelPendingCommands: () => false,
    forContents: (...args: Parameters<BrowserCdpEngine["forContents"]>) =>
      routeEngine(inner.forContents(...args), route),
  };

  const isOverride = (property: string | symbol): property is keyof typeof overrides =>
    typeof property === "string" &&
    Object.hasOwn(overrides, property) &&
    (property === "forContents" || route.hostTabId() !== undefined);
  return new Proxy(inner, {
    get(target, property) {
      if (property === "dialog" && route.viewer && route.hostTabId() !== undefined) {
        const open = route.viewer.dialog();
        return open ? { ...open, agent: false } : undefined;
      }
      if (isOverride(property)) return overrides[property];
      // biome-ignore lint/plugin: the engine's private fields need the real instance as `this`, so methods are bound to it.
      const value = Reflect.get(target, property, target);
      return typeof value === "function" ? value.bind(target) : value;
    },
  });
}

/** Dialogs and cursor of a hosted page for remote viewers (the engine methods BrowserHost.startView reads). */
function viewerOverrides(
  viewer: HostedViewerState,
  call: <A>(run: (tabId: string) => Promise<A>) => Effect.Effect<A, BrowserOperationError>,
  host: Pick<RustPageHostPort, "handleDialog">,
) {
  return {
    onDialogChange: (listener: () => void) => viewer.onDialogChange(listener),
    onCursorChange: (listener: (electronType: string) => void) =>
      viewer.onCursor((css) => listener(electronCursorType(css))),
    answerPersonDialog: (id: string, accept: boolean): Effect.Effect<void, BrowserOperationError> =>
      call(async (tabId) => {
        if (viewer.dialog()?.id !== id) throw new Error(DIALOG_CLOSED_ERROR);
        await host.handleDialog(tabId, accept);
      }).pipe(Effect.asVoid),
  };
}

const DIALOG_CLOSED_ERROR = "This dialog is closed. A person answered it, or the page closed it. Read the tab again.";

/** The Electron cursor type (see browser-cursor.ts) of a CSS cursor name: Electron calls the arrow "pointer" and the hand "hand". */
export function electronCursorType(css: string): string {
  if (css === "pointer") return "hand";
  if (css === "default" || css === "auto") return "pointer";
  return css;
}

/** The page's `copy` and clipboard writes, as one script that waits (at most 20 s) for the next copy by the person. */
const HOSTED_PAGE_COPY_WAIT = (script: string) =>
  `Promise.race([${script}, new Promise((resolve) => setTimeout(() => resolve(null), 20000))])`;
const PAGE_COPY_RETRY_MS = 500;

/** `startScreencast` of a hosted tab: frames of the shared host cast, paced like the Electron engine's. */
function screencastOverride(
  hub: RustScreencastPort,
  call: <A>(run: (tabId: string) => Promise<A>) => Effect.Effect<A, BrowserOperationError>,
  host: Pick<RustPageHostPort, "setViewport" | "viewportGet" | "viewportClear" | "evaluate">,
) {
  const viewports = new ViewerViewports(host);
  return (
    options: BrowserScreencastOptions,
    onFrame: (frame: BrowserScreencastFrame) => void,
    onEnded?: (error: unknown) => void,
  ): Effect.Effect<() => Effect.Effect<void>, BrowserOperationError> =>
    call(async (tabId) => {
      let sequence = 0;
      let stopped = false;
      const held = options.viewport ? { ...options.viewport } : null;
      const pacer = createFramePacer<{ image: Uint8Array; width: number; height: number }>((frame) => {
        if (stopped) return;
        sequence += 1;
        onFrame({ ...frame, sequence });
      });
      const stop = await hub.subscribe(
        tabId,
        { quality: options.quality, maxWidth: options.maxWidth, maxHeight: options.maxHeight },
        (frame) => pacer.offer(frame),
        (reason) => {
          if (stopped) return;
          stopped = true;
          pacer.stop();
          void viewports.release(tabId, held);
          onEnded?.(new Error(reason));
        },
      );
      if (held) {
        await viewports.push(tabId, held).catch(async (error) => {
          await stop();
          throw error;
        });
      }
      // The person's copy in the page (`onPageCopy`): wait for the next one, ask again, until the view stops.
      const watchCopies = async () => {
        const onPageCopy = options.onPageCopy;
        if (!onPageCopy) return;
        while (!stopped) {
          try {
            const { value } = await host.evaluate(tabId, HOSTED_PAGE_COPY_WAIT(PAGE_COPY_SCRIPT));
            if (stopped) return;
            if (typeof value === "string" && value.length > 0) onPageCopy(value);
            else await new Promise((resolve) => setTimeout(resolve, 50));
          } catch {
            if (!stopped) await new Promise((resolve) => setTimeout(resolve, PAGE_COPY_RETRY_MS));
          }
        }
      };
      void watchCopies();
      return () =>
        Effect.promise(async () => {
          const wasStopped = stopped;
          stopped = true;
          pacer.stop();
          await stop();
          if (!wasStopped) await viewports.release(tabId, held);
        });
    });
}

/**
 * The sizes remote viewers asked for (TS `#viewViewports`). The first viewer remembers the size the page had (the panel's, or
 * the window's own); when the last viewer leaves, the page gets that size back, and while others remain the newest of them.
 */
export class ViewerViewports {
  readonly #host: Pick<RustPageHostPort, "setViewport" | "viewportGet" | "viewportClear">;
  readonly #held: Array<{ width: number; height: number }> = [];
  #base: { width: number | null; height: number | null; scale: number | null } | null = null;

  constructor(host: Pick<RustPageHostPort, "setViewport" | "viewportGet" | "viewportClear">) {
    this.#host = host;
  }

  async push(tabId: string, viewport: { width: number; height: number }): Promise<void> {
    if (this.#held.length === 0) this.#base = await this.#host.viewportGet(tabId);
    this.#held.push(viewport);
    try {
      await this.#host.setViewport(tabId, viewport.width, viewport.height, 1);
    } catch (error) {
      this.#remove(viewport);
      throw error;
    }
  }

  async release(tabId: string, viewport: { width: number; height: number } | null): Promise<void> {
    if (!viewport || !this.#remove(viewport)) return;
    try {
      const top = this.#held.at(-1);
      if (top) {
        await this.#host.setViewport(tabId, top.width, top.height, 1);
        return;
      }
      const base = this.#base;
      this.#base = null;
      if (base?.width != null && base.height != null)
        await this.#host.setViewport(tabId, base.width, base.height, base.scale ?? 1);
      else await this.#host.viewportClear(tabId);
    } catch {
      // The tab is gone or the host stopped: nothing to restore.
    }
  }

  #remove(viewport: { width: number; height: number }): boolean {
    const index = this.#held.indexOf(viewport);
    if (index < 0) return false;
    this.#held.splice(index, 1);
    return true;
  }
}

/** Navigation of a hosted tab: a url, or history/reload. */
export async function hostNavigation(
  host: Pick<RustBrowserHost, "navigate" | "reload" | "back" | "forward">,
  hostTabId: string,
  step: { url: string } | { direction: "back" | "forward" | "reload" },
  timeoutMs: number,
): Promise<void> {
  if ("url" in step) await host.navigate(hostTabId, step.url, "load", timeoutMs);
  else if (step.direction === "reload") await host.reload(hostTabId);
  else if (step.direction === "back") await host.back(hostTabId);
  else await host.forward(hostTabId);
}

/**
 * Cookie banner watcher. A hosted tab's watcher runs in the host (it starts itself on DOMContentLoaded for owned tabs and
 * the flags pushed with the in-use signal stop it), so "refuse" needs no call and "stop" is `consentStop`; any other tab
 * keeps the Electron script (`electron`).
 */
export function cookieBannerRoute(
  action: "refuse" | "stop",
  hosted: { host: Pick<RustBrowserHost, "consentStop">; hostTabId: string } | undefined,
  electron: () => void,
  onError: (error: unknown) => void,
): void {
  if (!hosted) {
    electron();
    return;
  }
  if (action === "stop") hosted.host.consentStop(hosted.hostTabId).catch(onError);
}

export type PopupRefusal =
  | "error.backend.popupSecureInput"
  | "error.backend.popupUnsupportedAddress"
  | "error.advanced.browserOff"
  | "error.backend.popupTabLimit"
  | "error.backend.browserLowMemory";

/**
 * Why a popup of a hosted tab is not opened as an app tab (the same order and texts as the Electron
 * `setWindowOpenHandler`), or undefined when it may open. A popup that starts at about:blank has no address to check yet.
 */
export function popupRefusal(state: {
  openerSecret: boolean;
  url: string;
  addressAllowed: (url: string) => boolean;
  browserOn: boolean;
  privateOpener: boolean;
  hasCapacity: boolean;
  memoryLow: boolean;
}): PopupRefusal | undefined {
  const blank = state.url === "" || state.url === "about:blank";
  if (state.openerSecret) return "error.backend.popupSecureInput";
  if (!blank && !state.addressAllowed(state.url)) return "error.backend.popupUnsupportedAddress";
  if (!state.browserOn && !state.privateOpener) return "error.advanced.browserOff";
  if (!state.hasCapacity) return "error.backend.popupTabLimit";
  if (state.memoryLow) return "error.backend.browserLowMemory";
  return undefined;
}

export interface CardFillPolicy {
  checkOrigin: (origin: string, servedByWorker: boolean) => void;
  allowFill: () => Effect.Effect<boolean, BrowserOperationError>;
  onFill: () => void;
}

const CARD_DESCRIBE_FUNCTION = `function() {
  const description = (${CARD_FIELD_DESCRIPTION_FUNCTION}).call(this);
  const box = this.getBoundingClientRect();
  description.place = JSON.stringify([box.x, box.y, box.width, box.height]);
  return description;
}`;

/**
 * Card fill of a hosted page: TS `BrowserCdpEngine.fillCard` with the page steps going through the host (`nodeCall`).
 * Every rule stays: an HTTPS page and field, the origin checks and the approval callbacks of the caller (nothing is typed
 * before `allowFill` says yes), fields that take the value, no form that sends fields in the address, the fingerprint of
 * each field re-checked before it is written, the page not changing in between, the value hidden in everything reported.
 */
async function fillHostedCard(
  tabId: string,
  route: RustPageRoute,
  inner: BrowserCdpEngine,
  targets: BrowserCardTargets,
  card: VaultCardSecret,
  policy: CardFillPolicy,
  deadline: number,
): Promise<BrowserCardFillResult> {
  const documentAtStart = route.state().document;
  const unavailable = (field: BrowserCardField, reason: string) => new Error(`The ${field} target ${reason}`);
  const call = (
    target: BrowserTarget,
    declaration: string,
    args: Array<string | number | boolean> = [],
    options: { focus?: boolean; insertText?: string } = {},
  ) => route.host.nodeCall(tabId, hostTarget(target), declaration, args, options).then((answer) => answer.value);
  const fields: Array<{
    field: BrowserCardField;
    target: BrowserTarget;
    tag: string;
    text: string;
    fingerprint: string;
  }> = [];
  const places = new Set<string>();
  for (const field of BROWSER_CARD_FIELDS) {
    const target = targets[field];
    if (!target) continue;
    checkDeadline(deadline);
    const described = await call(target, CARD_DESCRIBE_FUNCTION);
    const description = parseCardFieldDescription(described);
    if (!description?.connected)
      throw unavailable(field, "is unavailable here. Take a fresh snapshot, or use request_takeover.");
    if (!description.secure) throw unavailable(field, "is not in an HTTPS page. Use request_takeover.");
    policy.checkOrigin(description.origin, !description.network);
    if (description.disabled || !cardFieldAccepts(field, description))
      throw unavailable(field, "is not an enabled field that takes this value.");
    if (description.sendsGet && (field === "number" || field === "securityCode"))
      throw unavailable(field, "is in a form that sends its fields in the page address. Use request_takeover.");
    const text = cardFieldText(field, card, description);
    if (text === null)
      throw unavailable(field, "has no saved value on this card. Leave it to the user with request_takeover.");
    const fingerprint = await call(target, CARD_FIELD_FINGERPRINT_FUNCTION);
    if (typeof fingerprint !== "string") throw unavailable(field, "is unavailable. Take a fresh snapshot.");
    const place = isDynamicRecord(described) && typeof described.place === "string" ? described.place : "";
    const identity = `${description.origin} ${fingerprint} ${place}`;
    if (places.has(identity)) throw new Error("Each card field needs its own target.");
    places.add(identity);
    fields.push({ field, target, tag: description.tag, text, fingerprint });
  }
  if (!(await Effect.runPromise(policy.allowFill().pipe(Effect.mapError((error) => error.cause))))) {
    return { filled: [], unconfirmed: [] };
  }
  checkDeadline(deadline);
  if (route.state().document !== documentAtStart) throw new Error("The card page changed. Take a fresh snapshot.");
  // Hide the value in everything the app reports (the host's snapshots and this engine's titles, addresses, logs).
  inner.rememberCard(card.number, card.securityCode);
  await route.host.cardFilled(tabId, card.number, card.securityCode);
  policy.onFill();
  const filled: BrowserCardField[] = [];
  const unconfirmed: BrowserCardField[] = [];
  try {
    for (const entry of fields) {
      checkDeadline(deadline);
      if (route.state().document !== documentAtStart) throw new Error("The card page changed.");
      if (entry.tag === "select") {
        await call(entry.target, CARD_SELECT_OPTION_FUNCTION, [
          entry.field === "expYear" ? "year" : "month",
          card.expMonth,
          card.expYear,
          entry.fingerprint,
        ]);
        filled.push(entry.field);
        continue;
      }
      await call(entry.target, CARD_FIELD_SELECT_FUNCTION, [entry.fingerprint], {
        focus: true,
        insertText: entry.text,
      });
      filled.push(entry.field);
      const holds = await call(entry.target, CARD_FIELD_CHECK_FUNCTION, [
        entry.text,
        entry.field !== "nameOnCard",
      ]).catch(() => false);
      if (holds !== true) unconfirmed.push(entry.field);
    }
  } catch (error) {
    throw new Error(
      `Card fill stopped. Filled fields: ${filled.join(", ") || "none"}. Read the page before you continue. ${error instanceof Error ? inner.scrubText(error.message) : ""}`.trim(),
    );
  }
  return { filled, unconfirmed };
}

/**
 * TS `BrowserCdpEngine.fillFields` for a hosted page: every field is checked by the same page function
 * (FILL_FIELD_STATE_FUNCTION: plain text input, never password/code/card, visible, same origin, top frame), selected,
 * typed with insertText and read back. The host's ref check ("Stale browser reference...") stands in for the role, name
 * and text comparison with the snapshot. A document change (the route's document counter) stops the fill.
 */
async function fillHostedFields(
  tabId: string,
  route: RustPageRoute,
  revision: number,
  fields: readonly { ref: string; text: string }[],
  deadline: number,
  progress: BrowserFillFieldsProgress,
  checkPolicy: () => void,
): Promise<void> {
  const failure = (reason: BrowserFillFieldsFailure["reason"]) => new BrowserFillFieldsFailure({ reason });
  const documentAtStart = route.state().document;
  const origin = new URL((await route.host.location(tabId)).url).origin;
  const checkDocument = () => {
    if (progress.stopped || Date.now() >= deadline) throw failure("deadline");
    if (route.state().document !== documentAtStart) throw failure("document_changed");
    try {
      checkPolicy();
    } catch (error) {
      if (error instanceof BrowserFillFieldsFailure) throw error;
      throw failure("policy_changed");
    }
  };
  const state = async (
    target: BrowserTarget,
    expected: string | null,
    select: boolean,
    text: string | null,
    requireActive: boolean,
    options: { focus?: boolean; insertText?: string } = {},
  ): Promise<string> => {
    const { value } = await route.host.nodeCall(
      tabId,
      hostTarget(target),
      FILL_FIELD_STATE_FUNCTION,
      [expected, origin, select, text, requireActive],
      options,
    );
    if (typeof value !== "string") throw failure("target_changed");
    return value;
  };
  const prepared: Array<{ target: BrowserTarget; fingerprint: string; empty: boolean; text: string }> = [];
  for (const [index, field] of fields.entries()) {
    progress.failedIndex = index;
    checkDocument();
    const target: BrowserTarget = { kind: "ref", ref: field.ref, revision };
    const resolved = await route.host.resolveTarget(tabId, target).catch((error: unknown) => {
      if (error instanceof Error && error.message.startsWith("Stale browser reference"))
        throw failure("stale_snapshot");
      throw failure(Date.now() >= deadline ? "deadline" : "invalid_target");
    });
    if (resolved.targetId !== null) throw failure("invalid_target");
    const fingerprint = await state(target, null, false, null, false).catch(() => {
      throw failure("invalid_target");
    });
    prepared.push({ target, fingerprint, empty: JSON.parse(fingerprint)[1] === "", text: field.text });
  }
  progress.failedIndex = null;
  for (const [index, field] of prepared.entries()) {
    progress.failedIndex = index;
    checkDocument();
    await state(field.target, field.fingerprint, false, null, false);
    await state(field.target, field.fingerprint, true, null, false, { focus: true });
    checkDocument();
    await state(field.target, field.fingerprint, false, null, true);
    checkDocument();
    progress.uncertainIndex = index;
    if (field.text.length > 0) {
      await state(field.target, field.fingerprint, false, null, true, { insertText: field.text });
    } else if (!field.empty) {
      await route.host.press(tabId, "Backspace");
    }
    checkPolicyAfterInput(checkPolicy);
    if (route.state().document !== documentAtStart) throw failure("document_changed");
    await state(field.target, field.fingerprint, false, field.text, false);
    if (route.state().document !== documentAtStart) throw failure("document_changed");
    progress.confirmed.push(index);
    progress.uncertainIndex = null;
  }
  progress.failedIndex = null;
}

function checkPolicyAfterInput(checkPolicy: () => void): void {
  try {
    checkPolicy();
  } catch (error) {
    if (error instanceof BrowserFillFieldsFailure) throw error;
    throw new BrowserFillFieldsFailure({ reason: "policy_changed" });
  }
}

/** What `prepareSecret` of the Electron engine returns (the caller, BrowserHost.prepareSecret, is the same for both). */
export interface HostedSecretEntry {
  enter: (
    values: readonly string[],
    vault: boolean,
    onSubmitSent: () => void,
  ) => Effect.Effect<void, BrowserOperationError>;
  clear: (secrets: readonly string[]) => Effect.Effect<boolean, BrowserOperationError>;
  hide: (secret: string, shown: boolean) => void;
  kinds: Array<{ password: boolean; oneTimeCode: boolean }>;
  hiddenPasswordFill: boolean;
  servedByWorker: boolean;
  origin: string;
}

/**
 * Secure authentication of a hosted page: TS `BrowserCdpEngine.prepareSecret` with the page steps going through the host
 * (`nodeCall`, same page functions from browser-secret-fields.ts). The checks stay: fields are enabled, editable inputs of one
 * frame and one origin (http or https), fingerprints (form action, method, names) re-checked before every write, the page
 * not changing in between (document counter), a hidden password field only for the saved-login fill, the page scanned for the
 * typed secret afterwards and the secret hidden in everything the app reports. The secret only travels in the arguments of
 * host calls (never in a snapshot, log or error text).
 */
async function prepareHostedSecret(
  tabId: string,
  route: RustPageRoute,
  inner: BrowserCdpEngine,
  targets: BrowserTarget[],
  submission: "on_input" | "enter" | "click",
  submitTarget: BrowserTarget | undefined,
  singlePassword: boolean,
  hold: (pending: Promise<unknown>) => void,
): Promise<HostedSecretEntry> {
  const generation = route.state().document;
  const changed = () => route.state().document !== generation;
  const reason = (error: unknown) => (error instanceof Error ? error.message : String(error));
  const labels = [
    ...targets.map((_, index) => (targets.length === 1 ? "The field target" : `Field target ${index + 1}`)),
    ...(submitTarget ? ["submitTarget"] : []),
  ];
  const all = [...targets, ...(submitTarget ? [submitTarget] : [])];
  const call = (
    target: BrowserTarget,
    declaration: string,
    args: Array<string | number | boolean | null> = [],
    options: { focus?: boolean; insertText?: string; through?: string } = {},
  ) =>
    route.host
      .nodeCall(tabId, hostTarget(target), declaration, args, { frameWorld: true, ...options })
      .then((answer) => answer.value);
  const identities: string[] = [];
  const documents: string[] = [];
  let fieldOrigin = "";
  for (const [index, target] of all.entries()) {
    const input = index < targets.length;
    let resolved: Awaited<ReturnType<typeof route.host.resolveTarget>>;
    try {
      resolved = await route.host.resolveTarget(tabId, hostTarget(target));
    } catch (error) {
      throw new Error(`${labels[index]}: ${reason(error)}`);
    }
    const valid = await call(target, SECRET_TARGET_FUNCTION, [input]).catch(() => false);
    if (typeof valid !== "string")
      throw new Error(
        input
          ? `${labels[index]} is not an enabled, editable password, text, tel, or number input of this page. Target the input itself, not its label or container.`
          : `${labels[index]} is not on this page. Take a fresh snapshot and target the page's submit button.`,
      );
    const documentId = await call(target, documentIdFunctionDeclaration()).catch(() => null);
    if (typeof documentId !== "string") throw new Error(`${labels[index]} is not on this page. Take a fresh snapshot.`);
    if (documents[0] !== undefined && (documents[0] !== documentId || fieldOrigin !== valid))
      throw new Error(`${labels[index]} is in another frame than the first field target. Target one form.`);
    fieldOrigin = valid;
    documents.push(documentId);
    identities.push(`${resolved.targetId ?? "main"}:${resolved.backendNodeId ?? "none"}`);
  }
  const inputTargets = targets;
  const button = submitTarget;
  if (new Set(identities.slice(0, targets.length)).size !== targets.length)
    throw new Error("Authentication fields must be distinct.");
  const fingerprints: string[] = [];
  for (const [index, target] of all.entries()) {
    const value = await call(target, SECRET_FINGERPRINT_FUNCTION).catch(() => null);
    if (typeof value !== "string") throw new Error(`${labels[index]} is no longer available. Take a fresh snapshot.`);
    fingerprints.push(value);
  }
  const kinds: Array<{ password: boolean; oneTimeCode: boolean }> = [];
  const hiddenPasswords: boolean[] = [];
  let servedByWorker = false;
  for (const target of inputTargets) {
    const kind = await call(target, SECRET_KIND_FUNCTION);
    kinds.push({
      password: isDynamicRecord(kind) && kind.password === true,
      oneTimeCode: isDynamicRecord(kind) && kind.oneTimeCode === true,
    });
    hiddenPasswords.push(isDynamicRecord(kind) && kind.hiddenPassword === true);
    servedByWorker ||= !isDynamicRecord(kind) || kind.network !== true;
  }
  const firstInput = inputTargets[0];
  let companionFingerprint: string | undefined;
  if (singlePassword && firstInput && !kinds[0]?.password) {
    const value = await call(firstInput, SECRET_FINGERPRINT_FUNCTION, [], {
      through: SECRET_HIDDEN_PASSWORD_FUNCTION,
    }).catch(() => undefined);
    if (typeof value === "string") companionFingerprint = value;
  }
  if (submission === "enter" && hiddenPasswords.at(-1))
    throw new Error(
      "The password field is hidden, so Enter cannot be pressed in it. Use submission=click with the page's sign-in button as submitTarget.",
    );
  if (changed()) throw new Error("Authentication page changed.");

  const writeHidden = (target: BrowserTarget, text: string, through?: string) =>
    call(target, SECRET_WRITE_HIDDEN_FUNCTION, [fieldOrigin, text], through === undefined ? {} : { through });
  const run = <A>(work: () => Promise<A>): Effect.Effect<A, BrowserOperationError> =>
    browserCall(async () => {
      try {
        return await work();
      } catch (error) {
        // The host explains a tab it no longer has with its own text.
        const note = await route.host.tabsClosedNote(tabId).catch(() => null);
        if (note?.message) throw new Error(note.message);
        throw error;
      }
    });
  const enter = (values: readonly string[], vault: boolean, onSubmitSent: () => void) =>
    run(async () => {
      const pageChanged = () => {
        if (changed()) throw new Error("Authentication page changed.");
      };
      const changedTarget = () => new Error("Authentication target changed.");
      const sequence = [...inputTargets, ...(button ? [button] : [])];
      for (const [index, node] of sequence.entries()) {
        if ((await call(node, SECRET_FINGERPRINT_FUNCTION)) !== fingerprints[index]) throw changedTarget();
        const valid = await call(node, SECRET_ENTER_VALID_FUNCTION, [fieldOrigin, index < inputTargets.length]);
        if (valid !== true) throw changedTarget();
      }
      const companion = companionFingerprint !== undefined && firstInput !== undefined ? firstInput : undefined;
      if (vault && companion) {
        const through = { through: SECRET_HIDDEN_PASSWORD_FUNCTION };
        if ((await call(companion, SECRET_FINGERPRINT_FUNCTION, [], through)) !== companionFingerprint)
          throw changedTarget();
        const text = values[0];
        if (text === undefined || values.length !== 1) throw changedTarget();
        await writeHidden(companion, text, SECRET_HIDDEN_PASSWORD_FUNCTION);
      }
      for (const [index, node] of inputTargets.entries()) {
        if (vault && companion) break;
        pageChanged();
        const text = values[index];
        if (text === undefined) throw changedTarget();
        if (hiddenPasswords[index]) {
          await writeHidden(node, text);
          continue;
        }
        await call(node, SECRET_SELECT_FUNCTION, [fieldOrigin], { focus: true, insertText: text });
        pageChanged();
      }
      if (submission === "on_input" || changed()) return;
      if (submission === "click" && button) {
        await call(button, SECRET_BUTTON_READY_FUNCTION, [fieldOrigin, fingerprints.at(-1) ?? null]);
        pageChanged();
        onSubmitSent();
        await route.host.click(tabId, { target: hostTarget(button) });
      } else if (submission === "enter") {
        const last = inputTargets.at(-1);
        if (!last) throw changedTarget();
        if ((await call(last, SECRET_FINGERPRINT_FUNCTION)) !== fingerprints[inputTargets.length - 1])
          throw changedTarget();
        await call(last, "function() { return true; }", [], { focus: true });
        onSubmitSent();
        await route.host.press(tabId, "Enter");
      }
    }).pipe(
      Effect.catch((error) => {
        const why = secureInputFailure(error);
        return Effect.fail(
          browserFailure(
            new Error(
              `Secure authentication could not be completed.${why ? ` ${why}` : ""} Take over to check the page.`,
            ),
          ),
        );
      }),
    );
  const clear = (secrets: readonly string[]) =>
    run(async () => {
      const wipe = `function() { this.value = ''; this.defaultValue = ''; return this.value === ''; }`;
      for (const node of inputTargets) if ((await call(node, wipe).catch(() => false)) !== true) return false;
      if (companionFingerprint !== undefined && firstInput) {
        const done = await call(firstInput, wipe, [], { through: SECRET_HIDDEN_PASSWORD_FUNCTION }).catch(() => false);
        if (done !== true) return false;
      }
      for (const secret of secrets) {
        const main = await route.host.automationCall(tabId, SECRET_SCAN_FUNCTION, [secret]);
        if (main.value !== false) return false;
        if (firstInput && (await call(firstInput, SECRET_SCAN_FUNCTION, [secret])) !== false) return false;
      }
      return true;
    }).pipe(Effect.catch(() => Effect.succeed(false)));
  const hide = (secret: string, shown: boolean) => {
    inner.rememberDocumentSecret(secret, shown);
    hold(route.host.documentSecret(tabId, secret, shown));
  };
  return {
    enter,
    clear,
    hide,
    kinds,
    hiddenPasswordFill: companionFingerprint !== undefined,
    servedByWorker,
    origin: fieldOrigin,
  };
}

function hostTarget(target: BrowserTarget): RustBrowserTarget {
  if (target.kind === "point") throw new Error("This operation requires an element target, not coordinates.");
  return target;
}
