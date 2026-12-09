// Page operations of a tab whose page lives in the Rust browser host's Chrome (`CODEBOT_RUST_BROWSER` plus
// `CODEBOT_RUST_BROWSER_PAGES`, both off by default). `routeEngine` wraps the Electron `BrowserCdpEngine` of a tab in a
// Proxy: for a tab that has a host tab the page operations below go to `host.*`, everything else (and every tab without a
// host tab) is the unchanged Electron engine. One dispatch point, no change to the tool layer.
//
// What is NOT covered (the host takes refs and points only, see status/p4-core.md "Tenth round"): css/role/text targets,
// element screenshots, press/scroll with a target, hover on a point, dialogs, card/secret fill, user-visible view.

import type {
  BrowserActionHistoryEntry,
  BrowserDiagnosticEntry,
  BrowserJsonValue,
  BrowserSnapshot,
  BrowserTarget,
} from "@codebot/contracts/ipc";
import { Effect } from "effect";
import type { NativeImage } from "electron";
import type { RustBrowserHost } from "../main/rust-bridge/browser";
import type {
  BrowserCdpEngine,
  BrowserScreencastFrame,
  BrowserScreencastOptions,
  BrowserViewportInput,
  SnapshotContext,
  SnapshotReadResult,
} from "./browser-cdp";
import { type BrowserOperationError, browserCall, browserFailure } from "./browser-effects";
import { createFramePacer } from "./browser-screencast-pacing";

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
  | "evaluate"
  | "screenshot"
  | "pageContains"
  | "tabsClosedNote"
  | "consentStop"
  | "paneInput"
  | "selectionText"
  | "setViewport"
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
}

const UNSUPPORTED =
  "This page runs in the Rust browser and accepts only element refs from the last snapshot (or x/y points) for this action. Take a snapshot and use a ref.";

type ActionDispatch = () => void;

function refOf(target: BrowserTarget | undefined, allowPoint = false): { ref: string } | { x: number; y: number } {
  if (target?.kind === "ref") return { ref: target.ref };
  if (allowPoint && target?.kind === "point") return { x: target.x, y: target.y };
  throw new Error(UNSUPPORTED);
}

const MODIFIER_BITS: Record<string, number> = { Alt: 1, Control: 2, Meta: 4, Shift: 8 };

export function modifierMask(modifiers: readonly string[] | undefined): number {
  let mask = 0;
  for (const modifier of modifiers ?? []) mask |= MODIFIER_BITS[modifier] ?? 0;
  return mask;
}

function checkDeadline(deadline: number | undefined): void {
  if (deadline !== undefined && Date.now() >= deadline) throw new Error("Browser operation timed out.");
}

export function routeEngine(inner: BrowserCdpEngine, route: RustPageRoute): BrowserCdpEngine {
  /** One host call. A host that no longer knows the tab explains why (limit, idle close) with its own text. */
  const call = <A>(run: (tabId: string) => Promise<A>): Effect.Effect<A, BrowserOperationError> =>
    browserCall(async () => {
      const tabId = route.hostTabId();
      if (tabId === undefined) throw new Error("Browser tab was closed.");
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
          snapshot,
          recommendImage,
          imageReason: recommendImage ? "The page is mostly drawn, not text." : "",
          challenge: null,
        };
      }),

    pageStatus: () =>
      call(async (tabId) => {
        const where = await route.host.location(tabId);
        return { title: where.title.slice(0, 500), url: where.url, loading: false, focus: null };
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
        let where: { ref: string } | { x: number; y: number };
        try {
          where = refOf(target, true);
        } catch (error) {
          return fail(error);
        }
        const extra = {
          ...(options.button ? { button: options.button } : {}),
          ...(options.clickCount ? { clickCount: options.clickCount } : {}),
          ...(options.modifiers?.length ? { modifiers: modifierMask(options.modifiers) } : {}),
        };
        return action(deadline, markDispatched, (tabId) => route.host.click(tabId, { ...where, ...extra }));
      }),

    hover: (target: BrowserTarget, deadline?: number, markDispatched?: ActionDispatch) =>
      Effect.suspend(() => {
        try {
          const { ref } = refOfOnly(target);
          return action(deadline, markDispatched, (tabId) => route.host.hover(tabId, ref));
        } catch (error) {
          return fail(error);
        }
      }),

    type: (
      target: BrowserTarget | undefined,
      text: string,
      options: { mode?: "replace" | "append" | undefined; submit?: boolean } = {},
      deadline?: number,
      markDispatched?: ActionDispatch,
    ) =>
      Effect.suspend(() => {
        try {
          const ref = target === undefined ? undefined : refOfOnly(target).ref;
          return action(deadline, markDispatched, async (tabId) => {
            await route.host.type(tabId, text, {
              ...(ref === undefined ? {} : { ref }),
              clear: ref !== undefined && (options.mode ?? "replace") === "replace",
            });
            if (options.submit === true) await route.host.press(tabId, "Enter");
          });
        } catch (error) {
          return fail(error);
        }
      }),

    press: (key: string, target: BrowserTarget | undefined, deadline?: number, markDispatched?: ActionDispatch) =>
      target === undefined
        ? action(deadline, markDispatched, (tabId) => route.host.press(tabId, key))
        : fail(new Error(UNSUPPORTED)),

    scroll: (
      target: BrowserTarget | undefined,
      deltaX: number,
      deltaY: number,
      deadline?: number,
      markDispatched?: ActionDispatch,
    ) =>
      Effect.suspend(() => {
        try {
          const at = target === undefined ? {} : refOf(target, true);
          if ("ref" in at) throw new Error(UNSUPPORTED);
          return action(deadline, markDispatched, (tabId) =>
            route.host.scroll(tabId, { dx: deltaX, dy: deltaY, ...at }),
          );
        } catch (error) {
          return fail(error);
        }
      }),

    selectOption: (target: BrowserTarget, values: string[], deadline?: number, markDispatched?: ActionDispatch) =>
      Effect.suspend(() => {
        try {
          const { ref } = refOfOnly(target);
          return action(deadline, markDispatched, (tabId) => route.host.select(tabId, ref, values));
        } catch (error) {
          return fail(error);
        }
      }),

    setChecked: (target: BrowserTarget, checked: boolean, deadline?: number, markDispatched?: ActionDispatch) =>
      Effect.suspend(() => {
        try {
          const { ref } = refOfOnly(target);
          return action(deadline, markDispatched, (tabId) => route.host.setChecked(tabId, ref, checked));
        } catch (error) {
          return fail(error);
        }
      }),

    drag: (source: BrowserTarget, target: BrowserTarget, deadline?: number, markDispatched?: ActionDispatch) =>
      Effect.suspend(() => {
        try {
          const from = refOfOnly(source).ref;
          const to = refOfOnly(target).ref;
          return action(deadline, markDispatched, (tabId) => route.host.drag(tabId, from, to));
        } catch (error) {
          return fail(error);
        }
      }),

    uploadFiles: (
      target: BrowserTarget,
      paths: string[],
      onResolved: (resolved: { inputId: string; documentId: string }) => void,
      deadline?: number,
      markDispatched?: ActionDispatch,
    ) =>
      Effect.suspend(() => {
        try {
          const { ref } = refOfOnly(target);
          // The host has no upload assignment ids yet: the ref and the document counter stand in for them.
          const assignment = { inputId: ref, documentId: String(route.state().document) };
          onResolved(assignment);
          return action(deadline, markDispatched, (tabId) => route.host.uploadFiles(tabId, ref, paths)).pipe(
            Effect.as(assignment),
          );
        } catch (error) {
          return fail(error);
        }
      }),

    evaluate: (
      expression: string,
      _awaitPromise?: boolean,
      _timeoutMs?: number,
      undefinedAsNull = false,
      maxBytes = 1_000_000,
    ): Effect.Effect<BrowserJsonValue, BrowserOperationError> =>
      call(async (tabId) => {
        const { value } = await route.host.evaluate(tabId, expression);
        if (value === undefined) {
          if (undefinedAsNull) return null;
          throw new Error("Evaluate returned undefined.");
        }
        const serialized = JSON.stringify(value);
        if (serialized.length > maxBytes) throw new Error(`Evaluate result is larger than ${maxBytes} bytes.`);
        return JSON.parse(serialized);
      }),

    screenshot: (target?: BrowserTarget) =>
      target === undefined
        ? call(async (tabId) => {
            const { data } = await route.host.screenshot(tabId, { format: "png" });
            return route.createImage(Buffer.from(data, "base64"));
          })
        : fail(new Error("Element screenshots are not available on this page yet. Take a screenshot of the page.")),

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
        if (condition.target) throw new Error(UNSUPPORTED);
        const deadline = Date.now() + timeoutMs;
        if (condition.text) {
          const { matched } = await route.host.pageContains(tabId, condition.text, Math.max(1, deadline - Date.now()));
          if (!matched) throw new Error("Browser wait condition timed out.");
        }
        while (condition.url) {
          const { url } = await route.host.location(tabId);
          if (url.includes(condition.url)) break;
          if (Date.now() >= deadline) throw new Error("Browser wait condition timed out.");
          await new Promise((resolve) => setTimeout(resolve, 250));
        }
      }),

    ...(route.screencast ? { startScreencast: screencastOverride(route.screencast, call, route.host) } : {}),

    // Input of a person (remote viewer, preview) reaches the page through the host's pane input.
    dispatchViewportInput: (input: BrowserViewportInput) =>
      call((tabId) => inOrder(() => route.host.paneInput(tabId, input))).pipe(Effect.asVoid),
    viewportSelectionText: (max: number) => call(async (tabId) => (await route.host.selectionText(tabId, max)).text),
    releaseViewButton: () => undefined,
    viewPress: () => null,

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
      if (isOverride(property)) return overrides[property];
      // biome-ignore lint/plugin: the engine's private fields need the real instance as `this`, so methods are bound to it.
      const value = Reflect.get(target, property, target);
      return typeof value === "function" ? value.bind(target) : value;
    },
  });
}

/** `startScreencast` of a hosted tab: frames of the shared host cast, paced like the Electron engine's. */
function screencastOverride(
  hub: RustScreencastPort,
  call: <A>(run: (tabId: string) => Promise<A>) => Effect.Effect<A, BrowserOperationError>,
  host: Pick<RustPageHostPort, "setViewport">,
) {
  return (
    options: BrowserScreencastOptions,
    onFrame: (frame: BrowserScreencastFrame) => void,
    onEnded?: (error: unknown) => void,
  ): Effect.Effect<() => Effect.Effect<void>, BrowserOperationError> =>
    call(async (tabId) => {
      let sequence = 0;
      let stopped = false;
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
          onEnded?.(new Error(reason));
        },
      );
      if (options.viewport) {
        await host.setViewport(tabId, options.viewport.width, options.viewport.height, 1).catch(async (error) => {
          await stop();
          throw error;
        });
      }
      return () =>
        Effect.promise(async () => {
          stopped = true;
          pacer.stop();
          await stop();
        });
    });
}

function refOfOnly(target: BrowserTarget): { ref: string } {
  if (target.kind === "ref") return { ref: target.ref };
  throw new Error(UNSUPPORTED);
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
