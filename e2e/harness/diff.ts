const LIMIT = 6;
const SHOWN = 160;

import type { Json } from "./scenario";

function isObject(value: Json | undefined): value is { [key: string]: Json } {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function show(value: Json | undefined): string {
  if (value === undefined) return "absent";
  const text = JSON.stringify(value);
  return text.length > SHOWN ? `${text.slice(0, SHOWN - 3)}...` : text;
}

function walk(
  left: Json | undefined,
  right: Json | undefined,
  path: string,
  names: [string, string],
  out: string[],
): void {
  if (out.length >= LIMIT || JSON.stringify(left) === JSON.stringify(right)) return;
  if (Array.isArray(left) && Array.isArray(right)) {
    if (left.length !== right.length)
      out.push(`${path} length: ${names[0]}=${left.length} ${names[1]}=${right.length}`);
    const length = Math.max(left.length, right.length);
    for (const index of Array.from({ length }, (_, at) => at))
      walk(left[index], right[index], `${path}[${index}]`, names, out);
    return;
  }
  if (isObject(left) && isObject(right)) {
    const keys = [...new Set([...Object.keys(left), ...Object.keys(right)])].sort();
    for (const key of keys) walk(left[key], right[key], `${path}.${key}`, names, out);
    return;
  }
  out.push(`${path}: ${names[0]}=${show(left)} ${names[1]}=${show(right)}`);
}

export function valueDiff(
  key: string,
  left: Json | undefined,
  right: Json | undefined,
  names: [string, string],
): string[] {
  const out: string[] = [];
  walk(left, right, key, names, out);
  return out;
}
