import { integerInRange, isBoundedString } from "./ipc-bounded-values";
import { isBoolean, isDynamicRecord, isNumber, isOneOf, isString } from "./runtime-values";

/**
 * Velm (the board app) inside Open Bot Code: the `velm` IPC group. The Rust core runs Velm's board server `velmd` on
 * 127.0.0.1 (crate `codebot-velm-host`); the channels are its renderer method names, and the shapes are its results
 * (`docs/rust-migration/status/velm-host.md`). Off unless `CODEBOT_VELM=1` (macOS and Windows): then `status` answers
 * a `disabled` status and the other calls fail.
 */
export const VELM_LIMITS = {
  /** A board id (velmd's name of the board). The host refuses longer ids. */
  boardId: 1_024,
  /** The title the renderer gives a new board. */
  newBoardTitle: 1_000,
  /** Rows of one board list. */
  boards: 10_000,
  /** A title, path, version or message in a reply. */
  text: 16_384,
  /** The start page of a board, relative to the Velm web bundle (`boards.html?board=<id>`). */
  bundlePath: 8_192,
  /** The API token of velmd (64 hex characters today). */
  tokenMin: 16,
  tokenMax: 512,
} as const;

export const VELM_PROBLEM_CODES = [
  "VELM_DISABLED",
  "VELM_UNSUPPORTED",
  "VELMD_NOT_FOUND",
  "VELM_DATA_DIR",
  "VELM_DATA_IN_USE",
  "VELMD_SPAWN_FAILED",
  "VELMD_START_TIMEOUT",
  "VELMD_EXITED",
  "VELMD_USAGE",
  "VELMD_TOO_OLD",
  "VELMD_UNHEALTHY",
  "VELM_UNAVAILABLE",
  "VELM_STOPPED",
  "VELM_SHUTTING_DOWN",
  "VELM_BOARD_NOT_FOUND",
  "VELMD_HTTP",
  "VELM_INVALID_PARAMS",
  "VELM_RUNNING",
] as const;

export type VelmProblemCode = (typeof VELM_PROBLEM_CODES)[number];

export interface VelmProblem {
  code: VelmProblemCode;
  message: string;
  /** velmd's HTTP status, for `VELMD_HTTP`. */
  status?: number;
}

const VELM_BINARY_SOURCES = ["env", "bundled", "dev"] as const;

export interface VelmBinary {
  path: string;
  source: (typeof VELM_BINARY_SOURCES)[number];
}

/** Fields of every status (diagnostics). */
export interface VelmStatusCommon {
  enabled: boolean;
  supported: boolean;
  /** Restarts after failures since the last start request. */
  restarts: number;
  lastProblem: VelmProblem | null;
  dataDir: string | null;
  /** A Velm web bundle the host found outside the app (diagnostics; the app serves its own copy under `/velm/`). */
  webDir: string | null;
  binary: VelmBinary | null;
}

/** `velm:status`, `velm:restart` and the `velm:changed` event. Never holds the token. */
export type VelmStatus = VelmStatusCommon &
  (
    | { state: "disabled"; code: "VELM_DISABLED" | "VELM_UNSUPPORTED"; message: string }
    | { state: "stopped" }
    | { state: "starting"; restarting: boolean }
    | { state: "running"; port: number; url: string; version: string | null; pid: number; generation: number }
    | { state: "failed"; code: VelmProblemCode; message: string }
  );

/** `velm:connect-info`: what the renderer gives the Velm iframe in `velm:init` (by postMessage, never in a URL). */
export interface VelmConnectInfo {
  /** `http://127.0.0.1:<port>`: the iframe's `apiBase`. */
  url: string;
  /** The same origin as `url`. */
  origin: string;
  port: number;
  token: string;
  /** A new number means velmd restarted with a new port and token. */
  generation: number;
  version: string | null;
}

/** One row of `velm:list-boards`. */
export interface VelmBoardSummary {
  id: string;
  title: string;
  items: number;
  /** Milliseconds since 1970. */
  modified: number;
}

/** `velm:open-board` and `velm:new-board`. */
export interface VelmOpenedBoard {
  id: string;
  title: string;
  /** The start page relative to the Velm bundle root (`boards.html?board=<id>`). */
  path: string;
}

/** `velm:take-pending-open` and the `velm:open-requested` event. */
export interface VelmPendingOpen {
  id: string;
  title: string;
}

export interface VelmBoardRef {
  id: string;
}

export interface VelmNewBoardInput {
  /** Without one (or blank) the host names the board "Untitled board". */
  title?: string;
}

/** The `velm:flush-requested` event: post `velm:flush` to the Velm iframe, then answer with `flushDone`. */
export interface VelmFlushRequest {
  id: number;
}

export interface VelmFlushDoneInput {
  id: number;
  /** True when some edits did not reach velmd. */
  unsaved: boolean;
}

export interface VelmFlushAccepted {
  /** False when no flush with this id waits (late or unknown). */
  accepted: boolean;
}

const LOOPBACK_HOSTS: ReadonlySet<string> = new Set(["127.0.0.1", "localhost", "[::1]"]);
const TOKEN = /^[\x21-\x7e]+$/u;
const BUNDLE_PATH = /^[a-z0-9][a-z0-9-]*\.html(?:\?[^\s#\\]*)?$/u;

/** Unicode control characters (category Cc, like Rust's `char::is_control`, which the host uses). */
function hasControlCharacter(value: string): boolean {
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    if (code < 0x20 || (code >= 0x7f && code <= 0x9f)) return true;
  }
  return false;
}

function isText(value: unknown): value is string {
  return isBoundedString(value, VELM_LIMITS.text);
}

function isNullableText(value: unknown): value is string | null {
  return value === null || isText(value);
}

function isCount(value: unknown): value is number {
  return isNumber(value) && Number.isSafeInteger(value) && value >= 0;
}

function isPort(value: unknown): value is number {
  return integerInRange(value, 1, 65_535);
}

export function isVelmProblemCode(value: unknown): value is VelmProblemCode {
  return isOneOf(VELM_PROBLEM_CODES, value);
}

/** A board id as the host takes it: not empty, at most `VELM_LIMITS.boardId` long, no control characters. */
export function isVelmBoardId(value: unknown): value is string {
  return isBoundedString(value, VELM_LIMITS.boardId) && value.length > 0 && !hasControlCharacter(value);
}

/** `http://<loopback host>:<port>` with nothing else (no user, path, query or fragment). */
export function isVelmLoopbackUrl(value: unknown): value is string {
  if (!isBoundedString(value, 64)) return false;
  try {
    const url = new URL(value);
    return (
      url.protocol === "http:" &&
      LOOPBACK_HOSTS.has(url.hostname) &&
      url.port !== "" &&
      url.username === "" &&
      url.password === "" &&
      url.pathname === "/" &&
      url.search === "" &&
      url.hash === "" &&
      value === url.origin
    );
  } catch {
    return false;
  }
}

function isVelmProblem(value: unknown): value is VelmProblem {
  return (
    isDynamicRecord(value) &&
    isVelmProblemCode(value.code) &&
    isText(value.message) &&
    (value.status === undefined || integerInRange(value.status, 100, 999))
  );
}

function isVelmBinary(value: unknown): value is VelmBinary {
  return isDynamicRecord(value) && isText(value.path) && isOneOf(VELM_BINARY_SOURCES, value.source);
}

export function isVelmStatus(value: unknown): value is VelmStatus {
  if (!isDynamicRecord(value)) return false;
  const common =
    isBoolean(value.enabled) &&
    isBoolean(value.supported) &&
    isCount(value.restarts) &&
    (value.lastProblem === null || isVelmProblem(value.lastProblem)) &&
    isNullableText(value.dataDir) &&
    isNullableText(value.webDir) &&
    (value.binary === null || isVelmBinary(value.binary));
  if (!common) return false;
  switch (value.state) {
    case "disabled":
      return (value.code === "VELM_DISABLED" || value.code === "VELM_UNSUPPORTED") && isText(value.message);
    case "stopped":
      return true;
    case "starting":
      return isBoolean(value.restarting);
    case "running":
      return (
        isPort(value.port) &&
        isVelmLoopbackUrl(value.url) &&
        (value.version === null || isText(value.version)) &&
        isCount(value.pid) &&
        isCount(value.generation)
      );
    case "failed":
      return isVelmProblemCode(value.code) && isText(value.message);
    default:
      return false;
  }
}

export function isVelmConnectInfo(value: unknown): value is VelmConnectInfo {
  return (
    isDynamicRecord(value) &&
    isVelmLoopbackUrl(value.url) &&
    value.origin === value.url &&
    isPort(value.port) &&
    value.url.endsWith(`:${value.port}`) &&
    isString(value.token) &&
    value.token.length >= VELM_LIMITS.tokenMin &&
    value.token.length <= VELM_LIMITS.tokenMax &&
    TOKEN.test(value.token) &&
    isCount(value.generation) &&
    (value.version === null || isText(value.version))
  );
}

export function isVelmBoardSummary(value: unknown): value is VelmBoardSummary {
  return (
    isDynamicRecord(value) &&
    isVelmBoardId(value.id) &&
    isText(value.title) &&
    isCount(value.items) &&
    isCount(value.modified)
  );
}

export function isVelmBoardSummaries(value: unknown): value is VelmBoardSummary[] {
  return Array.isArray(value) && value.length <= VELM_LIMITS.boards && value.every(isVelmBoardSummary);
}

export function isVelmOpenedBoard(value: unknown): value is VelmOpenedBoard {
  return (
    isDynamicRecord(value) &&
    isVelmBoardId(value.id) &&
    isText(value.title) &&
    isBoundedString(value.path, VELM_LIMITS.bundlePath) &&
    BUNDLE_PATH.test(value.path)
  );
}

export function isVelmPendingOpen(value: unknown): value is VelmPendingOpen {
  return isDynamicRecord(value) && isVelmBoardId(value.id) && isText(value.title);
}

export function isVelmPendingOpenOrNull(value: unknown): value is VelmPendingOpen | null {
  return value === null || isVelmPendingOpen(value);
}

export function isVelmFlushRequest(value: unknown): value is VelmFlushRequest {
  return isDynamicRecord(value) && isCount(value.id);
}

export function isVelmFlushAccepted(value: unknown): value is VelmFlushAccepted {
  return isDynamicRecord(value) && isBoolean(value.accepted);
}

export function isVelmBoardRef(value: unknown): value is VelmBoardRef {
  return isDynamicRecord(value) && isVelmBoardId(value.id);
}

export function isVelmNewBoardInput(value: unknown): value is VelmNewBoardInput {
  return (
    isDynamicRecord(value) &&
    (value.title === undefined ||
      (isBoundedString(value.title, VELM_LIMITS.newBoardTitle) && !hasControlCharacter(value.title)))
  );
}

export function isVelmFlushDoneInput(value: unknown): value is VelmFlushDoneInput {
  return isDynamicRecord(value) && isCount(value.id) && isBoolean(value.unsaved);
}

/** The status while Velm is off in this app: the flag, the platform, or a missing Rust core. */
export function velmOffStatus(code: "VELM_DISABLED" | "VELM_UNSUPPORTED", message: string): VelmStatus {
  return {
    state: "disabled",
    code,
    message,
    enabled: code !== "VELM_DISABLED",
    supported: code !== "VELM_UNSUPPORTED",
    restarts: 0,
    lastProblem: null,
    dataDir: null,
    webDir: null,
    binary: null,
  };
}
