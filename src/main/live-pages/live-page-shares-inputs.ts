import type {
  LivePagePeopleInput,
  LivePageShareAddInput,
  LivePageShareChangeInput,
  LivePageShareRemoveInput,
  LivePageSharesInput,
} from "@codebot/contracts/ipc";
import { type DynamicRecord, isBoolean } from "@codebot/contracts/runtime-values";
import { isObject, requireString } from "../ipc/validation";

const MAX_PATH_LENGTH = 4096;
const MAX_PERSON_LENGTH = 255;
const MAX_QUERY_LENGTH = 100;
const MIN_QUERY_LENGTH = 2;
const SHARE_ID = /^\d{1,20}$/u;
const UNSAFE_TEXT = /[\p{Cc}\\]/u;

function requireInput(value: unknown): DynamicRecord {
  if (!isObject(value)) throw new Error("Invalid live page share input.");
  return value;
}

function requirePath(input: DynamicRecord): string {
  const path = requireString(input.path, "path", MAX_PATH_LENGTH);
  const [root, ...names] = path.split("/");
  const safe = root === "" && names.every((name) => name !== "" && name !== "." && name !== "..");
  if (!safe || UNSAFE_TEXT.test(path) || !path.toLowerCase().endsWith(".live")) {
    throw new Error("path must be the absolute path of a live page.");
  }
  return path;
}

function requireShareId(input: DynamicRecord): string {
  const shareId = requireString(input.shareId, "shareId");
  if (!SHARE_ID.test(shareId)) throw new Error("shareId must be a number.");
  return shareId;
}

function requireCanEdit(input: DynamicRecord): boolean {
  if (!isBoolean(input.canEdit)) throw new Error("canEdit must be a boolean.");
  return input.canEdit;
}

export function parseLivePageSharesInput(value: unknown): LivePageSharesInput {
  return { path: requirePath(requireInput(value)) };
}

export function parseLivePagePeopleInput(value: unknown): LivePagePeopleInput {
  const input = requireInput(value);
  const query = requireString(input.query, "query", MAX_QUERY_LENGTH).trim();
  if (query.length < MIN_QUERY_LENGTH) throw new Error("query is too short.");
  return { path: requirePath(input), query };
}

export function parseLivePageShareAddInput(value: unknown): LivePageShareAddInput {
  const input = requireInput(value);
  if (input.target !== "user" && input.target !== "group") throw new Error("target must be a user or a group.");
  return {
    path: requirePath(input),
    target: input.target,
    id: requireString(input.id, "id", MAX_PERSON_LENGTH),
    canEdit: requireCanEdit(input),
  };
}

export function parseLivePageShareChangeInput(value: unknown): LivePageShareChangeInput {
  const input = requireInput(value);
  return { path: requirePath(input), shareId: requireShareId(input), canEdit: requireCanEdit(input) };
}

export function parseLivePageShareRemoveInput(value: unknown): LivePageShareRemoveInput {
  const input = requireInput(value);
  return { path: requirePath(input), shareId: requireShareId(input) };
}
