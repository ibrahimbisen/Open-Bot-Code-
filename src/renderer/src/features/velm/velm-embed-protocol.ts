import {
  type DynamicRecord,
  isBoolean,
  isDynamicRecord,
  isNumber,
  isOneOf,
  isString,
} from "@codebot/contracts/runtime-values";
import { VELM_STAGE_ENTRY, velmStagePath } from "./velm-stage";

const VELM_EMBED_PROTOCOL = 1;

const MAX_BOARD_ID = 1_024;
const MAX_TITLE = 1_000;
const MAX_MESSAGE = 2_000;
const MAX_URL = 8_192;
const MAX_TABS = 10_000;
const MAX_FLUSH_ID = 128;

export type VelmThemeMode = "dark" | "light";

/** The app's clock, so Velm says times as the app does (protocol 1, `clock` in `velm:init` and `velm:set-theme`). */
export type VelmClock = "12" | "24";

export const VELM_THEME_COLOR_NAMES = [
  "canvas",
  "surface",
  "raised",
  "border",
  "text",
  "muted",
  "accent",
  "accentText",
  "onAccent",
  "danger",
] as const;

export type VelmThemeColorName = (typeof VELM_THEME_COLOR_NAMES)[number];

export type VelmThemeColors = Readonly<Partial<Record<VelmThemeColorName, string>>>;

export interface VelmTheme {
  readonly mode: VelmThemeMode;
  readonly colors: VelmThemeColors;
  readonly font: string | null;
  /** Left out of the message when unknown: Velm then follows its page's language. */
  readonly clock?: VelmClock | null;
}

export interface VelmConnection {
  readonly apiBase: string;
  readonly token: string;
}

export interface VelmBoard {
  readonly id: string;
  readonly title: string;
}

const VELM_FRAME_ERROR_CODES = [
  "init-timeout",
  "unauthorized",
  "api-unreachable",
  "no-webgpu",
  "gpu-unavailable",
  "board-missing",
  "bad-board",
  "internal",
] as const;

export type VelmFrameErrorCode = (typeof VELM_FRAME_ERROR_CODES)[number];

const FATAL_BY_DEFAULT: ReadonlySet<VelmFrameErrorCode> = new Set(["init-timeout", "unauthorized", "api-unreachable"]);

type VelmFrameMessage =
  | { readonly type: "hello"; readonly supported: boolean }
  | { readonly type: "ready" }
  | { readonly type: "state"; readonly board: VelmBoard | null; readonly tabs: number; readonly unsaved: boolean }
  | {
      readonly type: "error";
      readonly code: VelmFrameErrorCode;
      readonly message: string | null;
      readonly fatal: boolean;
    }
  | { readonly type: "flushed"; readonly id: string; readonly unsaved: boolean }
  | { readonly type: "open-link"; readonly url: string };

interface VelmThemeFields {
  readonly theme: VelmThemeMode;
  readonly colors: VelmThemeColors;
  readonly font?: string;
  readonly clock?: VelmClock;
}

interface VelmEnvelope {
  readonly protocol: typeof VELM_EMBED_PROTOCOL;
}

export type VelmHostMessage = VelmEnvelope &
  (
    | ({ readonly type: "velm:init"; readonly token: string; readonly apiBase: string } & VelmThemeFields)
    | ({ readonly type: "velm:set-theme" } & VelmThemeFields)
    | { readonly type: "velm:open-board"; readonly id: string }
    | { readonly type: "velm:visibility"; readonly visible: boolean }
    | { readonly type: "velm:flush"; readonly id: string }
  );

function boundedText(value: unknown, limit: number): string | null {
  return isString(value) && value.length > 0 && value.length <= limit ? value : null;
}

function webUrl(value: unknown): string | null {
  const text = boundedText(value, MAX_URL);
  if (text === null) return null;
  try {
    const url = new URL(text);
    return url.protocol === "https:" || url.protocol === "http:" ? url.href : null;
  } catch {
    return null;
  }
}

function boardOf(value: unknown): VelmBoard | null | undefined {
  if (value === null || value === undefined) return null;
  if (!isDynamicRecord(value)) return undefined;
  const id = boundedText(value.id, MAX_BOARD_ID);
  if (id === null) return undefined;
  return { id, title: isString(value.title) ? value.title.slice(0, MAX_TITLE) : "" };
}

function tabCount(value: unknown): number {
  return Array.isArray(value) ? Math.min(value.length, MAX_TABS) : 0;
}

function errorOf(data: DynamicRecord): VelmFrameMessage {
  const code = isOneOf(VELM_FRAME_ERROR_CODES, data.code) ? data.code : "internal";
  return {
    type: "error",
    code,
    message: boundedText(data.message, MAX_MESSAGE),
    fatal: isBoolean(data.fatal) ? data.fatal : FATAL_BY_DEFAULT.has(code),
  };
}

export function readVelmFrameMessage(data: unknown): VelmFrameMessage | null {
  if (!isDynamicRecord(data) || !isString(data.type)) return null;
  if (data.type === "velm:hello") {
    if (data.protocol === VELM_EMBED_PROTOCOL) return { type: "hello", supported: true };
    return isNumber(data.protocol) ? { type: "hello", supported: false } : null;
  }
  if (data.protocol !== VELM_EMBED_PROTOCOL) return null;
  switch (data.type) {
    case "velm:ready":
      return { type: "ready" };
    case "velm:state": {
      const board = boardOf(data.board);
      if (board === undefined) return null;
      return { type: "state", board, tabs: tabCount(data.tabs), unsaved: data.unsaved === true };
    }
    case "velm:error":
      return errorOf(data);
    case "velm:flushed": {
      const id = boundedText(data.id, MAX_FLUSH_ID);
      return id === null ? null : { type: "flushed", id, unsaved: data.unsaved !== false };
    }
    case "velm:open-link": {
      const url = webUrl(data.url);
      return url === null ? null : { type: "open-link", url };
    }
    default:
      return null;
  }
}

export function velmEmbedOrigin(location: Pick<Location, "origin">): string | null {
  return location.origin && location.origin !== "null" ? location.origin : null;
}

export function isVelmFrameEvent(
  event: Pick<MessageEvent, "origin" | "source">,
  frame: Window | null,
  origin: string,
): boolean {
  return frame !== null && event.source === frame && event.origin === origin;
}

export function velmFrameUrl(base: string, board: string | null): string {
  const url = new URL(velmStagePath(VELM_STAGE_ENTRY), base);
  url.searchParams.set("embed", "1");
  if (board !== null) url.searchParams.set("board", board);
  return url.href;
}

function themeFields(theme: VelmTheme): VelmThemeFields {
  return {
    theme: theme.mode,
    colors: theme.colors,
    ...(theme.font === null ? {} : { font: theme.font }),
    ...(theme.clock === "12" || theme.clock === "24" ? { clock: theme.clock } : {}),
  };
}

export function velmInitMessage(connection: VelmConnection, theme: VelmTheme): VelmHostMessage {
  return {
    type: "velm:init",
    protocol: VELM_EMBED_PROTOCOL,
    token: connection.token,
    apiBase: connection.apiBase,
    ...themeFields(theme),
  };
}

export function velmThemeMessage(theme: VelmTheme): VelmHostMessage {
  return { type: "velm:set-theme", protocol: VELM_EMBED_PROTOCOL, ...themeFields(theme) };
}

export function velmOpenBoardMessage(id: string): VelmHostMessage {
  return { type: "velm:open-board", protocol: VELM_EMBED_PROTOCOL, id };
}

export function velmVisibilityMessage(visible: boolean): VelmHostMessage {
  return { type: "velm:visibility", protocol: VELM_EMBED_PROTOCOL, visible };
}

export function velmFlushMessage(id: string): VelmHostMessage {
  return { type: "velm:flush", protocol: VELM_EMBED_PROTOCOL, id };
}
