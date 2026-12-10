import { randomBytes } from "node:crypto";
import { eventPayloadHandler, type IpcGroupHandlers } from "./ipc/define-ipc-group";

/**
 * W-17: the main side acts only on paths it handed out. A renderer sends an opaque id (`obc-file:<32 hex>`) in the
 * place of a path; the id works only in the window (`webContents`) it was minted for, lives until that window is
 * destroyed, and at most 256 stay per window (the oldest is dropped).
 */
export const FILE_ID_PREFIX = "obc-file:";
export const FILE_GRANT_LIMIT = 256;
export const FILE_NOT_GRANTED = "File not granted. Drop or choose the file again.";

const FILE_ID_PATTERN = /^obc-file:[0-9a-f]{32}$/;

/** The part of an Electron `webContents` the grants need. */
export interface GrantOwner {
  readonly id: number;
  once?(event: "destroyed", listener: () => void): unknown;
}

const grants = new Map<number, Map<string, string>>();
const chosen = new Map<number, Set<string>>();

export function isFileId(value: unknown): value is string {
  return typeof value === "string" && FILE_ID_PATTERN.test(value);
}

export function mintFileGrant(owner: GrantOwner, path: string): string {
  if (typeof path !== "string" || path.length === 0 || /[\0\r\n]/.test(path)) throw new Error(FILE_NOT_GRANTED);
  let own = grants.get(owner.id);
  if (!own) {
    own = new Map();
    grants.set(owner.id, own);
    owner.once?.("destroyed", () => forgetFileGrants(owner.id));
  }
  for (const [id, granted] of own) if (granted === path) return id;
  const id = `${FILE_ID_PREFIX}${randomBytes(16).toString("hex")}`;
  own.set(id, path);
  while (own.size > FILE_GRANT_LIMIT) {
    const oldest = own.keys().next().value;
    if (oldest === undefined) break;
    own.delete(oldest);
  }
  return id;
}

/** The real path of an id minted for this window; any other value (a raw path, another window's id) is refused. */
export function resolveFileGrant(ownerId: number, value: unknown): string {
  const path = isFileId(value) ? grants.get(ownerId)?.get(value) : undefined;
  if (path === undefined) throw new Error(FILE_NOT_GRANTED);
  return path;
}

export function resolveFileGrants(ownerId: number, values: readonly unknown[]): string[] {
  return values.map((value) => resolveFileGrant(ownerId, value));
}

/**
 * A path main itself returned from an open dialog to this window (a dialog result the page sends back, such as
 * `projects:choose-folder` then `projects:add-folder`). Same lifetime and limit as the ids; it is not an id.
 */
export function rememberChosenPath(owner: GrantOwner, path: string): void {
  let own = chosen.get(owner.id);
  if (!own) {
    own = new Set();
    chosen.set(owner.id, own);
    if (!grants.has(owner.id)) owner.once?.("destroyed", () => forgetFileGrants(owner.id));
  }
  own.delete(path);
  own.add(path);
  while (own.size > FILE_GRANT_LIMIT) {
    const oldest = own.values().next().value;
    if (oldest === undefined) break;
    own.delete(oldest);
  }
}

/** An id of this window, or a path main returned to this window from a dialog; anything else is refused. */
export function resolveFileGrantOrChosen(ownerId: number, value: unknown): string {
  if (typeof value === "string" && chosen.get(ownerId)?.has(value)) return value;
  return resolveFileGrant(ownerId, value);
}

export function forgetFileGrants(ownerId: number): void {
  grants.delete(ownerId);
  chosen.delete(ownerId);
}

/** Preload-only: the preload turns a real dropped `File` into a path and asks for its id. Not on the page API. */
export function fileGrantIpcHandlers(): Pick<IpcGroupHandlers, "fileGrants"> {
  return {
    fileGrants: {
      grantFile: eventPayloadHandler(parseGrantPath, (event, path) => mintFileGrant(event.sender, path)),
    },
  };
}

function parseGrantPath(value: unknown): string {
  if (typeof value !== "string" || value.length === 0 || value.length > 4096) throw new Error(FILE_NOT_GRANTED);
  return value;
}
