// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/schemas.json: (1) advertisedJsonSchema over every real tool schema of the app plus hand-made zod
// schemas (the raw z.toJSONSchema output is the input of the Rust `compact`, the zod conversion itself stays TypeScript);
// (2) withSchemaTypes / nullStructuredItemPaths with random string-typed arguments over those schemas. Run from the repo root:
//   bun crates/runtime/tools/record-schemas.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { z } from "zod";
import { BROWSER_TOOL_DEFINITIONS } from "../../../src/backend/browser-tools";
import { CODEBOT_TOOL_DEFINITIONS } from "../../../src/backend/codebot-tools";
import { advertisedJsonSchema } from "../../../src/backend/agent/advertised-json-schema";
import { nullStructuredItemPaths, withSchemaTypes } from "../../../src/backend/agent/schema-typed-arguments";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });
function rng(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const pick = <T>(r: () => number, l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;

const zods: { name: string; schema: z.ZodType }[] = [
  ...CODEBOT_TOOL_DEFINITIONS.map((d) => ({ name: `codebot.${d.name}`, schema: z.strictObject(d.shape) })),
  ...BROWSER_TOOL_DEFINITIONS.map((d: any) => ({ name: `browser.${d.name}`, schema: d.schema as z.ZodType })),
];
const tagged = z.discriminatedUnion("action", [
  z.strictObject({ action: z.literal("a"), x: z.string().min(1).max(5), y: z.number().int().min(0) }),
  z.strictObject({ action: z.literal("b"), x: z.string(), z: z.array(z.string()).max(3) }),
  z.strictObject({ action: z.literal("c"), y: z.boolean() }),
]);
const hand: { name: string; schema: z.ZodType }[] = [
  { name: "hand.tagged", schema: z.strictObject({ call: tagged, n: z.number().multipleOf(2).optional() }) },
  { name: "hand.taggedTop", schema: tagged },
  { name: "hand.union", schema: z.object({ v: z.union([z.string(), z.number(), z.string()]), w: z.union([z.union([z.string(), z.null()]), z.boolean()]) }) },
  { name: "hand.single", schema: z.object({ v: z.union([z.object({ k: z.string() }), z.object({ k: z.string() })]) }) },
  { name: "hand.nested", schema: z.object({ list: z.array(z.object({ id: z.string().regex(/^a/), tags: z.array(z.string()).min(1).optional() })), map: z.record(z.string(), z.number()), tup: z.tuple([z.string(), z.number()]) }) },
  { name: "hand.enum", schema: z.object({ mode: z.enum(["x", "y"]), lit: z.literal(5), def: z.string().default("d"), nul: z.string().nullable() }) },
  { name: "hand.oneOf", schema: z.xor ? (z as any).xor([z.object({ t: z.literal("p"), q: z.string() }), z.object({ t: z.literal("r"), s: z.string() })]) : z.string() },
];

const schemas: any[] = [];
for (const { name, schema } of [...zods, ...hand]) {
  try {
    const raw = z.toJSONSchema(schema, { target: "draft-7", unrepresentable: "any" });
    schemas.push({ name, raw, result: advertisedJsonSchema(schema) });
  } catch (e: any) {
    console.log("skipped", name, String(e?.message ?? e).slice(0, 60));
  }
}

// ---- typed arguments --------------------------------------------------------------------------------------------
function sample(r: () => number, schema: any, depth: number): any {
  if (depth > 3 || typeof schema !== "object" || schema === null) return "x";
  const options: any[] = [schema, ...(schema.anyOf ?? []), ...(schema.oneOf ?? [])];
  const s = pick(r, options.filter((o) => typeof o === "object" && o !== null));
  const type = Array.isArray(s.type) ? pick(r, s.type) : s.type;
  let v: any;
  if (s.enum) v = pick(r, s.enum);
  else if (type === "object" || s.properties) {
    v = {};
    for (const [k, p] of Object.entries(s.properties ?? {})) if (r() < 0.7) v[k] = sample(r, p, depth + 1);
    if (r() < 0.1) v.extra = "e";
  } else if (type === "array") v = Array.from({ length: Math.floor(r() * 3) }, () => (r() < 0.12 ? null : sample(r, s.items ?? {}, depth + 1)));
  else if (type === "integer" || type === "number") v = pick(r, [5, -3, 2.5, 0, 1e21, 9007199254740993]);
  else if (type === "boolean") v = r() < 0.5;
  else if (type === "null") v = null;
  else v = pick(r, ["text", "", " 7 ", "true"]);
  if (r() < 0.45 && v !== null) v = typeof v === "string" ? v : r() < 0.85 ? (typeof v === "object" ? JSON.stringify(v) : String(v)) : v;
  if (r() < 0.05) v = pick(r, [" 12 ", "1e2", "-0", "007", "1.5e400", "NaN", "[1,", "{\"a\":1.0}", "null", "[]", "{}"]);
  return v;
}
const typed: any[] = [];
for (const { name, result } of schemas) {
  for (let seed = 1; seed <= 12; seed++) {
    const r = rng(seed * 17 + name.length);
    const args = sample(r, result, 0);
    if (typeof args !== "object" || args === null || Array.isArray(args)) continue;
    typed.push({ schema: name, args, typed: withSchemaTypes(args, result), nullPaths: nullStructuredItemPaths(args, result) });
  }
}
// schema table first so cases refer to it by name
const table = Object.fromEntries(schemas.map((s) => [s.name, s.result]));
writeFileSync(join(out, "schemas.json"), `${JSON.stringify({ schemas, table: undefined, typed })}\n`);
console.log(JSON.stringify({ schemas: schemas.length, typed: typed.length, changed: typed.filter((t) => JSON.stringify(t.typed) !== JSON.stringify(t.args)).length, nulls: typed.filter((t) => t.nullPaths.length).length }));
