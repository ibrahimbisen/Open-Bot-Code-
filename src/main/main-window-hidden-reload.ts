import { randomUUID } from "node:crypto";
import { type HiddenReloadAnswer, IPC_ENDPOINTS } from "@codebot/contracts/ipc";
import { createCodeBotLogger, toLogValue } from "@codebot/logging";
import type { BrowserWindow } from "electron";
import { sendToRenderer } from "./renderer-ipc";

const logger = createCodeBotLogger("main-window-hidden-reload");

const SECOND_MS = 1_000;
const MINUTE_MS = 60 * SECOND_MS;

export interface HiddenReloadPolicy {
  hiddenMs: number;
  limitMb: number;
  gapMs: number;
  checkMs: number;
  askAgainMs: number;
  answerMs: number;
}

const HIDDEN_RELOAD_POLICY: HiddenReloadPolicy = {
  hiddenMs: 10 * MINUTE_MS,
  limitMb: 900,
  gapMs: 30 * MINUTE_MS,
  checkMs: MINUTE_MS,
  askAgainMs: 5 * MINUTE_MS,
  answerMs: 10 * SECOND_MS,
};

export function readHiddenReloadPolicy(environment: NodeJS.ProcessEnv, isPackaged: boolean): HiddenReloadPolicy | null {
  if (environment.CODEBOT_HIDDEN_RELOAD === "0") return null;
  if (isPackaged) return HIDDEN_RELOAD_POLICY;
  const positive = (name: string): number | null => {
    const value = Number(environment[name]);
    return Number.isFinite(value) && value > 0 ? value : null;
  };
  const hiddenSeconds = positive("CODEBOT_DEV_HIDDEN_RELOAD_SECONDS");
  const limitMb = positive("CODEBOT_DEV_HIDDEN_RELOAD_LIMIT_MB");
  const gapSeconds = positive("CODEBOT_DEV_HIDDEN_RELOAD_GAP_SECONDS");
  if (hiddenSeconds === null && limitMb === null && gapSeconds === null) return HIDDEN_RELOAD_POLICY;
  const hiddenMs = hiddenSeconds === null ? HIDDEN_RELOAD_POLICY.hiddenMs : hiddenSeconds * SECOND_MS;
  const gapMs = gapSeconds === null ? HIDDEN_RELOAD_POLICY.gapMs : gapSeconds * SECOND_MS;
  const checkMs = Math.min(HIDDEN_RELOAD_POLICY.checkMs, Math.max(SECOND_MS, hiddenMs / 4));
  return {
    hiddenMs,
    limitMb: limitMb ?? HIDDEN_RELOAD_POLICY.limitMb,
    gapMs,
    checkMs,
    askAgainMs: Math.min(HIDDEN_RELOAD_POLICY.askAgainMs, Math.max(checkMs, hiddenMs)),
    answerMs: HIDDEN_RELOAD_POLICY.answerMs,
  };
}

export interface HiddenReloadDependencies {
  policy: () => HiddenReloadPolicy | null;
  canReload: () => boolean;
  appBlockers: () => string[];
  reload: () => Promise<void>;
}

export interface HiddenReload {
  answer: (answer: HiddenReloadAnswer) => void;
}

interface AskedReload {
  requestId: string;
  limitMb: number;
  timer: ReturnType<typeof setTimeout>;
}

export function followHiddenReload(
  window: BrowserWindow,
  checkMs: number,
  dependencies: HiddenReloadDependencies,
): HiddenReload {
  const contents = window.webContents;
  let hiddenSince: number | null = null;
  let pageLoadedAt = Date.now();
  let askedAt = Number.NEGATIVE_INFINITY;
  let asked: AskedReload | null = null;
  let reloading = false;

  const hidden = () => !window.isVisible() || window.isMinimized();
  const pageBusy = () => contents.isDestroyed() || contents.isLoading() || contents.isCrashed();

  function blockers(): string[] {
    const found = [...dependencies.appBlockers()];
    if (contents.isCurrentlyAudible()) found.push("audio");
    if (contents.isDevToolsOpened()) found.push("devtools");
    return found;
  }

  function forgetAsked(): void {
    if (asked) clearTimeout(asked.timer);
    asked = null;
  }

  function shown(): void {
    hiddenSince = null;
    forgetAsked();
  }

  function check(): void {
    if (window.isDestroyed()) return;
    const now = Date.now();
    if (!hidden()) {
      hiddenSince = null;
      return;
    }
    hiddenSince ??= now;
    const policy = dependencies.policy();
    if (!policy || asked || reloading || pageBusy() || !dependencies.canReload()) return;
    if (now - hiddenSince < policy.hiddenMs || now - pageLoadedAt < policy.gapMs || now - askedAt < policy.askAgainMs)
      return;
    askedAt = now;
    const found = blockers();
    if (found.length > 0) {
      logger.info("The hidden main window keeps its page for now.", { blockers: found });
      return;
    }
    const requestId = randomUUID();
    const answerMs = policy.answerMs;
    asked = {
      requestId,
      limitMb: policy.limitMb,
      timer: setTimeout(() => {
        if (asked?.requestId === requestId) asked = null;
      }, answerMs),
    };
    if (!sendToRenderer(window, IPC_ENDPOINTS.hiddenReload.request, { requestId })) forgetAsked();
  }

  function answer(reply: HiddenReloadAnswer): void {
    const request = asked;
    if (!request || reply.requestId !== request.requestId) return;
    forgetAsked();
    const memoryMb = Math.round(reply.memoryMb);
    if (memoryMb < request.limitMb) return;
    const found = [...reply.blockers, ...blockers()];
    if (found.length > 0) {
      logger.info("The hidden main window keeps its page for now.", { memoryMb, blockers: found });
      return;
    }
    if (window.isDestroyed() || !hidden() || pageBusy() || !dependencies.canReload()) return;
    reloading = true;
    logger.info("Reloading the hidden main window to free its memory.", { memoryMb });
    dependencies
      .reload()
      .catch((error: unknown) => logger.warn("Could not reload the hidden main window.", toLogValue(error)))
      .finally(() => {
        reloading = false;
      });
  }

  const timer = setInterval(check, checkMs);
  window.on("show", shown);
  window.on("restore", shown);
  window.on("focus", shown);
  contents.on("did-navigate", () => {
    pageLoadedAt = Date.now();
    forgetAsked();
  });
  window.once("closed", () => {
    clearInterval(timer);
    forgetAsked();
  });

  return { answer };
}
