import {
  type AccountUsageLimit,
  type AccountUsageWindow,
  type AgentProviderId,
  DEFAULT_PROVIDER_ACCOUNT_ID,
  isAgentProvider,
  type LeftoverAccount,
  type LeftoverSettings,
  type LeftoverWindow,
} from "@codebot/contracts/ipc";
import { CLAUDE_API_KEY_ACCOUNT_ID } from "@codebot/contracts/team-protocol/claude-api-key-v1";

export interface LeftoverAccountRef {
  provider: AgentProviderId;
  accountId: string;
}

const SHORT_WINDOW_MINUTES = 24 * 60;
const SAME_WINDOW_SECONDS = 60 * 60;

export function accountKey(account: LeftoverAccountRef): string {
  return `${account.provider}:${account.accountId}`;
}

export function sameAccount(left: LeftoverAccountRef, right: LeftoverAccountRef): boolean {
  return left.provider === right.provider && left.accountId === right.accountId;
}

export function limitAccount(limit: AccountUsageLimit): LeftoverAccountRef | null {
  if (!isAgentProvider(limit.id) || limit.readFailed) return null;
  const accountId = limit.accountId ?? DEFAULT_PROVIDER_ACCOUNT_ID;
  if (limit.id === "claude" && accountId === CLAUDE_API_KEY_ACCOUNT_ID) return null;
  return { provider: limit.id, accountId };
}

function leftoverWindow(window: AccountUsageWindow, nowSeconds: number): LeftoverWindow {
  const reset = window.resetsAt !== null && window.resetsAt <= nowSeconds;
  const left = reset ? 100 : Math.round(100 - window.usedPercent);
  return {
    leftPercent: Math.min(100, Math.max(0, left)),
    resetsAt: reset ? null : window.resetsAt,
    windowMinutes: window.windowDurationMins,
  };
}

export function limitWindows(
  limit: Pick<AccountUsageLimit, "primary" | "secondary" | "tertiary">,
  nowSeconds: number,
): { fiveHour: LeftoverWindow | null; weekly: LeftoverWindow | null } {
  const windows = [limit.primary, limit.secondary, limit.tertiary ?? null].filter(
    (window): window is AccountUsageWindow => window !== null,
  );
  const timed = windows.filter((window) => window.windowDurationMins !== null);
  const short = timed.filter((window) => (window.windowDurationMins ?? 0) <= SHORT_WINDOW_MINUTES);
  const long = timed.filter((window) => (window.windowDurationMins ?? 0) > SHORT_WINDOW_MINUTES);
  const fiveHour =
    short.sort((left, right) => (left.windowDurationMins ?? 0) - (right.windowDurationMins ?? 0))[0] ??
    (timed.length === 0 ? (limit.primary ?? null) : null);
  const weekly =
    long.sort((left, right) => (right.windowDurationMins ?? 0) - (left.windowDurationMins ?? 0))[0] ??
    (timed.length === 0 ? (limit.secondary ?? null) : null);
  return {
    fiveHour: fiveHour ? leftoverWindow(fiveHour, nowSeconds) : null,
    weekly: weekly ? leftoverWindow(weekly, nowSeconds) : null,
  };
}

export function ruleWindow(account: Pick<LeftoverAccount, "fiveHour" | "weekly">): LeftoverWindow | null {
  return account.weekly ?? account.fiveHour;
}

export function matchesRule(
  account: Pick<LeftoverAccount, "fiveHour" | "weekly">,
  settings: Pick<LeftoverSettings, "minLeftPercent" | "resetWithinHours">,
  nowSeconds: number,
): boolean {
  const window = ruleWindow(account);
  if (!window || window.resetsAt === null) return false;
  const untilReset = window.resetsAt - nowSeconds;
  return (
    window.leftPercent > settings.minLeftPercent && untilReset > 0 && untilReset <= settings.resetWithinHours * 3600
  );
}

export function leastLeft(account: Pick<LeftoverAccount, "fiveHour" | "weekly">): number | null {
  const lefts = [account.fiveHour, account.weekly].flatMap((window) => (window ? [window.leftPercent] : []));
  return lefts.length === 0 ? null : Math.min(...lefts);
}

export function aboveFloor(
  account: Pick<LeftoverAccount, "fiveHour" | "weekly">,
  settings: Pick<LeftoverSettings, "floorPercent">,
): boolean {
  const left = leastLeft(account);
  return left !== null && left >= settings.floorPercent;
}

export function newResetWindow(remindedFor: number | undefined, resetsAt: number): boolean {
  return remindedFor === undefined || Math.abs(remindedFor - resetsAt) > SAME_WINDOW_SECONDS;
}
