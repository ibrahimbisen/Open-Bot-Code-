// Records the per-route body codecs (request and response decoders of the optional routes) of the TypeScript
// Team protocol into crates/team/data/wire-schemas.json and crates/team/tests/fixtures/wire-*.json.
// Run: bun crates/team/tests/ts/record-wire.ts
//
// The decoder trees are read from a temporary copy of packages/contracts/src whose `admin-wire.ts` also keeps
// each combinator's arguments. The expected results always come from the REAL decoder (`optionalRouteCodec`).
import { cpSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { optionalRouteCodec } from "../../../../packages/contracts/src/team-protocol/optional-routes";
import { LEAVES } from "./wire-leaves";

const root = resolve(import.meta.dir, "../../../..");
const dataOut = join(root, "crates/team/data/wire-schemas.json");
const fixtureOut = join(root, "crates/team/tests/fixtures");

// Route groups, in the port order of docs/rust-migration/team-plan.md section 5.
const GROUPS: Record<string, RegExp> = {
  "host-info": /^\/v1\/(admin\/host\/(appearance|personality|timezone|turn-limits|voice-model|signal-home|machine)|host\/(personality|machine)|usage-credits|agent-colors|chat-colors)(\/|$)/,
};

const WIRE = `
import { isDynamicRecord, isString } from "../runtime-values";
const tag = (fn: any, schema: any) => { fn.schema = schema; return fn; };
export const string = (maximum: number) => tag((value: any) => { if (!isString(value) || value.length > maximum) throw new Error("Invalid admin text."); return value; }, { op: "string", max: maximum });
export const identifier = tag((value: any) => { if (!isString(value) || !value.length || value.length > 128) throw new Error("Invalid admin identifier."); return value; }, { op: "identifier" });
export const boolean = tag((value: any) => { if (typeof value !== "boolean") throw new Error("Invalid admin flag."); return value; }, { op: "boolean" });
export const count = tag((value: any) => { if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) throw new Error("Invalid admin count."); return value; }, { op: "count" });
export const oneOf = (...choices: string[]) => tag((value: any) => { if (!isString(value) || !choices.includes(value)) throw new Error("Invalid admin value."); return value; }, { op: "oneOf", choices });
export const nullable = (decode: any) => tag((value: any) => (value === null ? null : decode(value)), { op: "nullable", inner: decode });
export const list = (decode: any, maximum: number) => tag((value: any) => { if (!Array.isArray(value) || value.length > maximum) throw new Error("Invalid admin list."); return value.map(decode); }, { op: "list", inner: decode, max: maximum });
function record(value: any, fields: any) { if (!isDynamicRecord(value)) throw new Error("Invalid admin record."); return Object.fromEntries(Object.entries(fields).map(([key, decode]: any) => [key, decode(value[key])])); }
function sparseRecord(value: any, required: any, optional: any) { if (!isDynamicRecord(value)) throw new Error("Invalid admin record."); const decoded: any = record(value, required); for (const [key, decode] of Object.entries(optional) as any) if (value[key] !== undefined) decoded[key] = decode(value[key]); return decoded; }
export const fields = (required: any, optional: any = {}) => tag((value: any) => sparseRecord(value, required, optional), { op: "fields", required, optional });
export const variant = (cases: any) => tag((value: any) => { const decode = isDynamicRecord(value) && isString(value.kind) ? new Map(Object.entries(cases)).get(value.kind) : undefined; if (!decode) throw new Error("Invalid admin variant."); return (decode as any)(value); }, { op: "variant", cases });
export const empty = fields({});
const errorEnvelope = fields({ error: string(100_000) }, { code: string(128) });
export function adminRoute(request: any, response: any) { return { request, response: (status: number, value: any) => (status >= 400 ? errorEnvelope(value) : response(value)), reqD: request, resD: response }; }
`;

// ---- load the instrumented copy
const temp = mkdtempSync(join(tmpdir(), "wire-copy-"));
cpSync(join(root, "packages/contracts/src"), join(temp, "src"), { recursive: true });
writeFileSync(join(temp, "src/team-protocol/admin-wire.ts"), WIRE);
try { symlinkSync(join(root, "node_modules"), join(temp, "node_modules")); } catch {}
const RealMap = Map;
const made: Map<string, any>[] = [];
(globalThis as any).Map = class extends RealMap { constructor(it?: any) { super(it); made.push(this as any); } };
await import(join(temp, "src/team-protocol/optional-routes.ts"));
(globalThis as any).Map = RealMap;
const all: Map<string, any> = made.reduce((a, b) => (b.size > a.size ? b : a));

// ---- decoder tree -> schema JSON (leaf closures replaced by their LEAVES description)
const leafByFn = new RealMap<any, object>();
const missing: string[] = [];
function toSchema(d: any, path: string): any {
  const s = d?.schema;
  if (!s) {
    const known = leafByFn.get(d) ?? LEAVES[path];
    if (!known) { missing.push(path); return { op: "missing" }; }
    leafByFn.set(d, known);
    return known;
  }
  switch (s.op) {
    case "nullable": return { op: "nullable", inner: toSchema(s.inner, path + "[]") };
    case "list": return { op: "list", inner: toSchema(s.inner, path + "[]"), max: s.max };
    case "fields": {
      const conv = (m: any, mark: string) => Object.fromEntries(Object.entries(m).map(([k, v]) => [k, toSchema(v, path + mark + k)]));
      return { op: "fields", required: conv(s.required, "."), optional: conv(s.optional, "?") };
    }
    case "variant": return { op: "variant", cases: Object.fromEntries(Object.entries(s.cases).map(([k, v]) => [k, toSchema(v, path + "|" + k)])) };
    default: return s;
  }
}

// ---- input generation
const VALID_POOL: unknown[] = ["a", "default", "unlimited", "a0123456789abcdef", "#aabbcc", "00:00", "2020-01-01", "abc-1", "0123456789abcdef0123456789abcdef", "x".repeat(31), 0, 1, 5, 12, 64, 100, 128, 1024, 1000, 50.5, true];
const JUNK: unknown[] = [null, 0, -1, 1.5, 2 ** 53, 1e21, "", "x", "X".repeat(129), "#AABBCC", true, false, [], {}, [1], { a: 1 }];

function sample(s: any, depth = 0): unknown[] {
  switch (s.op) {
    case "string": return ["", "a", "é😀"];
    case "identifier": return ["id-1", "x".repeat(128)];
    case "boolean": return [true, false];
    case "count": return [0, 7];
    case "oneOf": return s.choices.slice(0, 4);
    case "nullable": return [null, ...sample(s.inner, depth)];
    case "list": return depth > 6 ? [[]] : [[], ...sample(s.inner, depth + 1).slice(0, 2).map((v: unknown) => [v]), ...(sample(s.inner, depth + 1).length ? [[sample(s.inner, depth + 1)[0], sample(s.inner, depth + 1)[0]]] : [])];
    case "fields": {
      const req = Object.entries(s.required);
      const opt = Object.entries(s.optional);
      const pick = (nth: number): Record<string, unknown> => {
        const o: Record<string, unknown> = {};
        for (const [k, v] of req) { const c = sample(v, depth + 1); o[k] = c[nth % c.length]; }
        return o;
      };
      const out: unknown[] = [pick(0), pick(1), pick(2)];
      if (opt.length) {
        const full = pick(0);
        for (const [k, v] of opt) full[k] = sample(v, depth + 1)[0];
        out.push(full);
        for (const [k, v] of opt) out.push({ ...pick(0), [k]: sample(v, depth + 1)[0] });
      }
      return out;
    }
    case "variant": return Object.entries(s.cases).flatMap(([k, v]) => sample(v, depth + 1).slice(0, 2).map((x) => (x && typeof x === "object" ? { ...(x as object), kind: k } : x)));
    case "regex": return ["#aabbcc", "default", "a0123456789abcdef", "abc-1", "a", "00:00", "2020-01-01", "ABC", "", "0123456789abcdef0123456789abcdef", "USD"];
    case "int": return [s.min, s.max, Math.floor((s.min + s.max) / 2), s.min - 1, s.max + 1, 1.5];
    case "num": return [s.min, s.max, (s.min + s.max) / 2, s.min - 0.5, s.max + 0.5];
    case "literalOr": return [s.literal, ...sample(s.inner, depth)];
    case "exactKeys": return sample(s.inner, depth);
    default: return VALID_POOL;
  }
}

function mutations(s: any, v: any, depth = 0): unknown[] {
  const out: unknown[] = [...JUNK];
  if (depth > 8) return out;
  switch (s.op) {
    case "nullable": out.push(...mutations(s.inner, v, depth)); break;
    case "list":
      if (Array.isArray(v) && v.length) {
        for (const m of mutations(s.inner, v[0], depth + 1).slice(0, 24)) out.push([m, ...v.slice(1)]);
        if (s.max <= 1000 && s.max >= 0 && s.max < 600) out.push(Array.from({ length: s.max + 1 }, () => v[0]), Array.from({ length: s.max }, () => v[0]));
      }
      break;
    case "fields":
      if (v && typeof v === "object" && !Array.isArray(v)) {
        out.push({ ...v, extraKey: 1 });
        for (const [k, c] of [...Object.entries(s.required), ...Object.entries(s.optional)] as [string, any][]) {
          const without = { ...v }; delete without[k]; out.push(without);
          if (k in v) for (const m of mutations(c, v[k], depth + 1).slice(0, 40)) out.push({ ...v, [k]: m });
        }
      }
      break;
    case "variant":
      if (v && typeof v === "object") { out.push({ ...v, kind: "future-kind" }, { ...v, kind: 7 }, { ...v, kind: "" }); const w = { ...v }; delete w.kind; out.push(w); }
      break;
    case "exactKeys": out.push(...mutations(s.inner, v, depth)); if (v && typeof v === "object") out.push({ ...v, zzz: 1 }); break;
    case "literalOr": out.push(...mutations(s.inner, v, depth)); break;
    case "string": out.push("y".repeat(s.max + 1), "y".repeat(s.max)); break;
    case "identifier": out.push("x".repeat(129)); break;
    default: break;
  }
  return out;
}

function run(fn: () => unknown): { ok: unknown } | { err: string } {
  try {
    const value = fn();
    return { ok: value === undefined ? null : JSON.parse(JSON.stringify(value)) };
  } catch (error) {
    return { err: error instanceof Error ? error.message : String(error) };
  }
}
const dedupe = (items: unknown[]): unknown[] => { const seen = new RealMap<string, unknown>(); for (const i of items) seen.set(JSON.stringify(i) ?? "undefined", i); return [...seen.values()]; };
const MAX_CASES = 45;
function pickCases(items: unknown[]): unknown[] {
  const unique = dedupe(items).filter((i) => i !== undefined);
  if (unique.length <= MAX_CASES) return unique;
  const out: unknown[] = []; const step = unique.length / MAX_CASES;
  for (let i = 0; i < MAX_CASES; i++) out.push(unique[Math.floor(i * step)]);
  return out;
}

// ---- main
const schemas: Record<string, object> = {};
const fixtures: Record<string, Record<string, unknown>> = {};
for (const [group, pattern] of Object.entries(GROUPS)) {
  const routes = [...all.keys()].filter((p) => pattern.test(p)).sort();
  if (!routes.length) throw new Error(`group ${group}: no routes`);
  fixtures[group] = {};
  for (const path of routes) {
    const c = all.get(path);
    if (!c.reqD) throw new Error(`${path}: custom codec, not table driven`);
    const request = toSchema(c.reqD, `${path} REQ`);
    const response = toSchema(c.resD, `${path} RES`);
    schemas[path] = { request, response };
    const real = optionalRouteCodec(path);
    if (!real) throw new Error(`${path}: no real codec`);
    const reqCases = pickCases([...sample(request).flatMap((v) => [v, ...mutations(request, v).slice(0, 45)]), null, [], "x", 1]);
    const resCases = pickCases([...sample(response).flatMap((v) => [v, ...mutations(response, v).slice(0, 45)]), null, [], "x", 1]);
    const envelope: unknown[] = [{ error: "x" }, { error: "x", code: "c" }, { error: "x", code: "c".repeat(129) }, { error: 5 }, {}, null, { code: "c" }];
    fixtures[group][path] = {
      request: reqCases.map((input) => ({ input, result: run(() => real.request(input)) })),
      response: [
        ...resCases.map((input) => ({ status: 200, input, result: run(() => real.response(200, input)) })),
        ...resCases.slice(0, 6).map((input) => ({ status: 204, input, result: run(() => real.response(204, input)) })),
        ...envelope.flatMap((input) => [400, 403, 500].map((status) => ({ status, input, result: run(() => real.response(status, input)) }))),
      ],
    };
  }
}
if (missing.length) {
  console.error("leaf checks without a description in wire-leaves.ts:\n" + missing.join("\n"));
  process.exit(1);
}
writeFileSync(dataOut, `${JSON.stringify(schemas, null, 1)}\n`);
let cases = 0;
for (const [group, data] of Object.entries(fixtures)) {
  writeFileSync(join(fixtureOut, `wire-${group}.json`), `${JSON.stringify(data)}\n`);
  for (const v of Object.values(data) as any[]) cases += v.request.length + v.response.length;
  console.log("wrote wire-" + group + ".json", Object.keys(data).length, "routes");
}
console.log("cases", cases, "routes", Object.keys(schemas).length);
rmSync(temp, { recursive: true, force: true });
