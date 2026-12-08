// Shared recorder of the version adapter fixtures: valid samples (adapter-samples.ts) are mutated at every node and
// run through the TypeScript adapter functions; the results are stored as the SHA-256 of the exact JSON text (or the
// error message). `tests/adapter.rs` replays the same cases through the Rust port and compares byte for byte.
import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";
import { SAMPLES, type Sample } from "./adapter-samples";

export type Fn = (sample: Sample, value: unknown) => unknown;
export interface FnTable {
  // form "c" = current shape input, "w" = wire shape input
  c: { req: Record<string, Fn>; res: Record<string, Fn> };
  w: { req: Record<string, Fn>; res: Record<string, Fn> };
  toWire: Fn;
}

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type Path = (string | number)[];
interface Mutation {
  p: Path;
  del?: true;
  set?: unknown;
}

const clone = <T>(value: T): T => JSON.parse(JSON.stringify(value));
const LENGTHS = [40, 64, 80, 120, 128, 160, 240, 254, 255, 256, 512, 2000, 2048, 4096, 8192, 20000, 100000, 2000000];

export function expand(set: unknown, original: unknown): unknown {
  if (set && typeof set === "object" && !Array.isArray(set)) {
    const record = set as Record<string, unknown>;
    if ("$pad" in record) {
      const text = typeof original === "string" ? original : "";
      return text.length >= (record.$pad as number) ? text.slice(0, record.$pad as number) : text + "x".repeat((record.$pad as number) - text.length);
    }
    return Object.fromEntries(Object.entries(record).map(([k, v]) => [k, expand(v, undefined)]));
  }
  if (Array.isArray(set)) return set.map((item) => expand(item, undefined));
  return set;
}

function getAt(root: any, path: Path): any {
  let node = root;
  for (const key of path) node = node?.[key as any];
  return node;
}

export function apply(base: unknown, mutation: Mutation): unknown {
  const root = clone(base) as any;
  if (mutation.p.length === 0) return expand(mutation.set, base);
  const parent = getAt(root, mutation.p.slice(0, -1));
  const key = mutation.p[mutation.p.length - 1] as any;
  if (mutation.del) {
    if (Array.isArray(parent)) parent.splice(key, 1);
    else delete parent[key];
  } else {
    parent[key] = expand(mutation.set, parent[key]);
  }
  return root;
}

function nodes(value: unknown, path: Path, out: { path: Path; value: unknown; parentIsArray: boolean }[], parentIsArray = false): void {
  if (path.length) out.push({ path, value, parentIsArray });
  if (Array.isArray(value)) value.forEach((item, index) => nodes(item, [...path, index], out, true));
  else if (value && typeof value === "object") for (const [k, v] of Object.entries(value)) nodes(v, [...path, k], out, false);
}

function outcome(fn: () => unknown): { ok: true; text: string } | { ok: false; message: string } {
  try {
    const value = fn();
    if (typeof value !== "string") throw new Error("adapter function must return JSON text");
    return { ok: true, text: value };
  } catch (error) {
    return { ok: false, message: error instanceof Error ? error.message : String(error) };
  }
}

export function record(fnTable: FnTable, maximumPerForm: number, source: Sample[] = SAMPLES): { samples: unknown[]; cases: unknown[]; failedBases: string[] } {
  const samples: unknown[] = [];
  const cases: unknown[] = [];
  const failedBases: string[] = [];
  const hash = (text: string) => ({ h: createHash("sha256").update(text).digest("hex"), n: text.length });
  const results = (sample: Sample, form: "c" | "w", value: unknown) => {
    const table = fnTable[form][sample.kind];
    const out: Record<string, unknown> = {};
    for (const [name, fn] of Object.entries(table)) {
      const result = outcome(() => fn(sample, clone(value)));
      out[name] = result.ok ? hash(result.text) : { e: result.message };
    }
    return out;
  };
  source.forEach((raw, index) => {
    const sample: Sample = { ...raw, value: clone(raw.value) };
    const wire = outcome(() => fnTable.toWire(sample, clone(sample.value)));
    if (!wire.ok) throw new Error(`${sample.id}: to-wire failed ${wire.message}`);
    const wireValue = JSON.parse(wire.text);
    samples.push({ id: sample.id, method: sample.method, path: sample.path, kind: sample.kind, status: sample.status, c: sample.value, w: wireValue });
    for (const form of ["c", "w"] as const) {
      if (Object.keys(fnTable[form][sample.kind]).length === 0) continue;
      const base = form === "c" ? sample.value : wireValue;
      const baseResults = results(sample, form, base);
      for (const [name, r] of Object.entries(baseResults)) if ((r as any).e) failedBases.push(`${sample.id} [${name}] ${(r as any).e}`);
      cases.push({ s: index, f: form, p: [], r: baseResults });
      const found: { path: Path; value: unknown; parentIsArray: boolean }[] = [];
      nodes(base, [], found);
      const mutations: Mutation[] = [];
      const firstFn = Object.values(fnTable[form][sample.kind])[0];
      const status = (value: unknown) => outcome(() => firstFn(sample, clone(value)));
      const same = (a: ReturnType<typeof status>, b: ReturnType<typeof status>) => a.ok === b.ok && (a.ok ? true : (a as any).message === (b as any).message);
      for (const node of found) {
        const v = node.value;
        mutations.push({ p: node.path, del: true });
        const sets: unknown[] = [null];
        if (typeof v === "string") sets.push("", 5, true, [], {});
        else if (typeof v === "number") sets.push("1", -1, 1.5, 0, 1e21, true);
        else if (typeof v === "boolean") sets.push(0, "true");
        else if (Array.isArray(v)) sets.push({}, "x", [null]);
        else if (v && typeof v === "object") sets.push([], "x", {}, { zz: 1 });
        for (const set of sets) if (JSON.stringify(set) !== JSON.stringify(v)) mutations.push({ p: node.path, set });
        if (typeof v === "string" && !process.env.NOPAD) {
          let previous = status(apply(base, { p: node.path, set: { $pad: 1 } }));
          for (const length of LENGTHS) {
            const below = status(apply(base, { p: node.path, set: { $pad: length } }));
            const above = status(apply(base, { p: node.path, set: { $pad: length + 1 } }));
            if (!same(below, above) || !same(previous, below)) {
              mutations.push({ p: node.path, set: { $pad: length } }, { p: node.path, set: { $pad: length + 1 } });
            }
            previous = above;
          }
        }
        if (v && typeof v === "object" && !Array.isArray(v)) mutations.push({ p: [...node.path, "zz"], set: 1 });
      }
      if (base && typeof base === "object" && !Array.isArray(base)) mutations.push({ p: ["zz"], set: 1 });
      for (const set of [null, [], "x", 0]) mutations.push({ p: [], set });
      const unique = [...new Map(mutations.map((m) => [JSON.stringify(m), m])).values()];
      const stride = Math.max(1, Math.ceil(unique.length / maximumPerForm));
      unique.forEach((mutation, position) => {
        const boundary = typeof mutation.set === "object" && mutation.set !== null && "$pad" in (mutation.set as object);
        if (!boundary && position % stride !== 0) return;
        const patched = apply(base, mutation);
        cases.push({ s: index, f: form, ...mutation, r: results(sample, form, patched) });
      });
    }
  });
  return { samples, cases, failedBases };
}

export function save(path: string, data: unknown): void {
  writeFileSync(path, JSON.stringify(data));
}
