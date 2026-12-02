import { isBoolean, isDynamicRecord, isNumber, isString } from "./runtime-values";

export interface LivePage {
  path: string;
  fileId: string;
  name: string;
  ownerId: string;
  ownerName: string;
  mine: boolean;
  canEdit: boolean;
  modifiedAt: number;
}

export interface LivePagesList {
  pages: LivePage[];
  complete: boolean;
}

export const LIVE_PAGE_PHASES = [
  "loading",
  "live",
  "saving",
  "saved",
  "updating",
  "update-waiting",
  "read-only",
  "unreadable",
  "unknown-format",
  "offline",
  "offline-changes",
  "missing",
  "too-large",
  "crashed",
  "signed-out",
  "failed",
] as const;
export type LivePagePhase = (typeof LIVE_PAGE_PHASES)[number];

export interface LivePageState {
  path: string;
  name: string;
  kind: "app" | "doc" | null;
  phase: LivePagePhase;
  canEdit: boolean;
}

export interface LivePageOpenInput {
  path: string;
}

export interface LivePageBounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface LivePagePlacement {
  bounds: LivePageBounds | null;
}

function parseLivePage(value: unknown): LivePage | null {
  if (
    !isDynamicRecord(value) ||
    !isString(value.path) ||
    !isString(value.fileId) ||
    !isString(value.name) ||
    !isString(value.ownerId) ||
    !isString(value.ownerName) ||
    !isBoolean(value.mine) ||
    !isBoolean(value.canEdit) ||
    !isNumber(value.modifiedAt)
  ) {
    return null;
  }
  return {
    path: value.path,
    fileId: value.fileId,
    name: value.name,
    ownerId: value.ownerId,
    ownerName: value.ownerName,
    mine: value.mine,
    canEdit: value.canEdit,
    modifiedAt: value.modifiedAt,
  };
}

export function parseLivePagesList(value: unknown): LivePagesList | null {
  if (!isDynamicRecord(value) || !Array.isArray(value.pages) || !isBoolean(value.complete)) return null;
  const pages: LivePage[] = [];
  for (const item of value.pages) {
    const page = parseLivePage(item);
    if (!page) return null;
    pages.push(page);
  }
  return { pages, complete: value.complete };
}

export function parseLivePageState(value: unknown): LivePageState | null {
  if (!isDynamicRecord(value) || !isString(value.path) || !isString(value.name) || !isBoolean(value.canEdit)) {
    return null;
  }
  const kind = value.kind;
  const phase = LIVE_PAGE_PHASES.find((known) => known === value.phase);
  if ((kind !== "app" && kind !== "doc" && kind !== null) || phase === undefined) return null;
  return { path: value.path, name: value.name, kind, phase, canEdit: value.canEdit };
}
