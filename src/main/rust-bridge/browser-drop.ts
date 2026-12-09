// Files dropped on the live view of a hosted page. The paths come from the app's own window (the preload turns each
// dropped File into its path), never from a remote viewer: the team protocol has no such input.
import { isDynamicRecord, isNumber, isString } from "@codebot/contracts/runtime-values";

export const MAX_DROPPED_FILES = 10;
const MAX_PATH_LENGTH = 4_096;

export interface LiveViewDrop {
  paths: string[];
  /** Fractions of the frame the person saw. */
  x: number;
  y: number;
  sequence?: number;
}

export function decodeLiveViewDrop(value: unknown): LiveViewDrop {
  if (!isDynamicRecord(value) || !Array.isArray(value.paths) || !isNumber(value.x) || !isNumber(value.y))
    throw new Error("Invalid dropped files.");
  const paths = value.paths;
  if (paths.length === 0 || paths.length > MAX_DROPPED_FILES) throw new Error("Invalid dropped files.");
  const checked = paths.map((path: unknown) => {
    if (!isString(path) || path === "" || path.length > MAX_PATH_LENGTH) throw new Error("Invalid dropped files.");
    return path;
  });
  const fraction = (n: number) => {
    if (!Number.isFinite(n) || n < 0 || n > 1) throw new Error("Invalid dropped files.");
    return n;
  };
  const sequence = value.sequence;
  if (sequence !== undefined && (!isNumber(sequence) || !Number.isInteger(sequence) || sequence < 0))
    throw new Error("Invalid dropped files.");
  return {
    paths: checked,
    x: fraction(value.x),
    y: fraction(value.y),
    ...(sequence === undefined ? {} : { sequence }),
  };
}
