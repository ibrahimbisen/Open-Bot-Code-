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
import { type BrowserOperationError, browserCall, browserFailure } from "./browser-effects";
import { createFramePacer } from "./browser-screencast-pacing";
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
        if (inner.revealsCardValue(condition.text, condition.url))
          throw new Error("A wait cannot name a filled card value.");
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

    // Card fill: the same rules and page functions as the Electron engine (browser-card-fill.ts), run through the host.
    fillCard: (targets: BrowserCardTargets, card: VaultCardSecret, policy: CardFillPolicy, deadline: number) =>
      call((tabId) => fillHostedCard(tabId, route, inner, targets, card, policy, deadline)),
    // Secure authentication (typed passwords and codes) is not ported to hosted pages yet: the caller falls back to takeover.
    prepareSecret: () =>
      fail(new Error("This page runs in the Rust browser, where secure typing is not available yet.")),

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

function hostTarget(target: BrowserTarget): RustBrowserTarget {
  if (target.kind === "point") throw new Error("This operation requires an element target, not coordinates.");
  return target;
}
