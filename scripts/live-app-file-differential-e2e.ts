import { execFileSync, spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { isDeepStrictEqual } from "node:util";
import {
  decodeLiveText,
  encodeLiveApp,
  isLiveApp,
  isLiveDoc,
  isWellFormed,
  LIVE_STORAGE_MAX_BYTES,
  liveStorageSize,
  mergeLiveStorage,
  parseLiveApp,
  sameLiveStorage,
} from "../src/main/live-pages/live-app-file";

const OUT = resolve(import.meta.dirname, "../.codebot-build/live-app-file-e2e");
const SWIFTC = "/usr/bin/swiftc";
const MAX_LISTED = 25;
const SWIFT_CRASH = "crash";

const DRIVER = String.raw`
import Foundation

func text(_ field: Substring) -> String { String(decoding: Data(base64Encoded: String(field))!, as: UTF8.self) }
func b64(_ s: String) -> String { Data(s.utf8).base64EncodedString() }
func storage(_ field: Substring) -> LiveAppFile.Storage {
    var out = LiveAppFile.Storage()
    if field == "!" { return out }
    let parts = field.split(separator: ",", omittingEmptySubsequences: false)
    for i in stride(from: 0, to: parts.count, by: 2) { out[text(parts[i])] = text(parts[i + 1]) }
    return out
}
func show(_ s: LiveAppFile.Storage) -> String {
    s.isEmpty ? "!" : s.map { b64($0.key) + "," + b64($0.value) }.joined(separator: ",")
}
func run(_ f: [Substring]) -> String {
    switch f[0] {
    case "parse":
        switch LiveAppFile.parse(text(f[1])) {
        case .page: return "page"
        case .app(let html, let s): return "app\t" + b64(html) + "\t" + show(s)
        case .unreadable(let html, _): return "unreadable\t" + b64(html)
        }
    case "is": return "\(LiveAppFile.isApp(text(f[1])) ? 1 : 0)\(LiveAppFile.isDoc(text(f[1])) ? 1 : 0)"
    case "encode": return b64(LiveAppFile.encode(html: text(f[1]), storage: storage(f[2])))
    case "decode": return b64(LiveAppFile.decodeText(Data(base64Encoded: String(f[1]))!))
    case "merge": return show(LiveAppFile.merge(base: storage(f[1]), local: storage(f[2]), remote: storage(f[3])))
    case "same": return LiveAppFile.same(storage(f[1]), storage(f[2])) ? "1" : "0"
    case "size": return String(LiveAppFile.size(storage(f[1])))
    case "limit": return String(LiveAppFile.maxStorageBytes)
    default: fatalError()
    }
}
while let line = readLine() {
    let answer = run(line.split(separator: "\t", omittingEmptySubsequences: false)) + "\n"
    FileHandle.standardOutput.write(Data(answer.utf8))
}
`;

type Entries = [string, string][];

type Case =
  | { op: "parse"; text: string }
  | { op: "is"; text: string }
  | { op: "encode"; html: string; storage: Entries }
  | { op: "decode"; bytes: Uint8Array }
  | { op: "merge"; base: Entries; local: Entries; remote: Entries }
  | { op: "same"; a: Entries; b: Entries }
  | { op: "size"; storage: Entries }
  | { op: "limit" };

interface Outcome {
  equal: boolean;
  numbersRewritten: boolean;
  exact: boolean;
  expected: string;
  actual: string;
}

interface OpResult {
  cases: number;
  equal: number;
  byteExact: number;
  numbersRewrittenBySwift: number;
  different: number;
}

interface Difference {
  group: string;
  input: Case;
  swift: string;
  typescript: string;
}

const b64 = (text: string) => Buffer.from(text, "utf8").toString("base64");
const unb64 = (text: string) => Buffer.from(text, "base64").toString("utf8");
const showEntries = (entries: Iterable<readonly [string, string]>) => {
  const parts = [...entries].map(([key, value]) => `${b64(key)},${b64(value)}`);
  return parts.length ? parts.join(",") : "!";
};
const readEntries = (field: string): Entries => {
  if (field === "!") return [];
  const parts = field.split(",").map(unb64);
  const entries: Entries = [];
  for (let index = 0; index < parts.length; index += 2) entries.push([parts[index] ?? "", parts[index + 1] ?? ""]);
  return entries;
};

function requestLine(input: Case): string {
  switch (input.op) {
    case "parse":
    case "is":
      return `${input.op}\t${b64(input.text)}`;
    case "encode":
      return `encode\t${b64(input.html)}\t${showEntries(input.storage)}`;
    case "decode":
      return `decode\t${Buffer.from(input.bytes).toString("base64")}`;
    case "merge":
      return `merge\t${showEntries(input.base)}\t${showEntries(input.local)}\t${showEntries(input.remote)}`;
    case "same":
      return `same\t${showEntries(input.a)}\t${showEntries(input.b)}`;
    case "size":
      return `size\t${showEntries(input.storage)}`;
    case "limit":
      return "limit";
  }
}

function runTypeScript(input: Case): string {
  switch (input.op) {
    case "parse": {
      const contents = parseLiveApp(input.text);
      if (contents.kind === "page") return "page";
      if (contents.kind === "unreadable") return `unreadable\t${b64(contents.html)}`;
      return `app\t${b64(contents.html)}\t${showEntries(contents.storage)}`;
    }
    case "is":
      return `${isLiveApp(input.text) ? 1 : 0}${isLiveDoc(input.text) ? 1 : 0}`;
    case "encode":
      return b64(encodeLiveApp(input.html, new Map(input.storage)));
    case "decode":
      return b64(decodeLiveText(input.bytes));
    case "merge":
      return showEntries(mergeLiveStorage(new Map(input.base), new Map(input.local), new Map(input.remote)));
    case "same":
      return sameLiveStorage(new Map(input.a), new Map(input.b)) ? "1" : "0";
    case "size":
      return String(liveStorageSize(new Map(input.storage)));
    case "limit":
      return String(LIVE_STORAGE_MAX_BYTES);
  }
}

function callSwift(binary: string, lines: string[]): string[] {
  const answers: string[] = [];
  while (answers.length < lines.length) {
    const input = `${lines.slice(answers.length).join("\n")}\n`;
    const result = spawnSync(binary, { input, maxBuffer: 2 ** 30, stdio: ["pipe", "pipe", "ignore"] });
    for (const answer of result.stdout.toString("utf8").split("\n").slice(0, -1)) answers.push(answer);
    if (answers.length < lines.length) answers.push(SWIFT_CRASH);
  }
  return answers;
}

const sorted = (entries: Iterable<readonly [string, string]>) =>
  JSON.stringify([...entries].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)));

function sameAsDoubles(a: Entries, b: Entries): boolean {
  const others = new Map(b);
  return a.every(([key, value]) => {
    const other = others.get(key);
    return other !== undefined && (value === other || isDeepStrictEqual(readAsDoubles(value), readAsDoubles(other)));
  });
}

function readAsDoubles(text: string) {
  try {
    return [JSON.parse(text, (_key, value: object | string | number | boolean | null) => (value === 0 ? 0 : value))];
  } catch {
    return text;
  }
}

function storageField(input: Case, output: string): string | null {
  if (output === SWIFT_CRASH) return null;
  if (input.op === "merge") return output;
  if (input.op === "parse" && output.startsWith("app\t")) return output.split("\t")[2] ?? null;
  return null;
}

function compareOutputs(binary: string, inputs: Case[]): Outcome[] {
  const expected = callSwift(binary, inputs.map(requestLine));
  const actual = inputs.map(runTypeScript);
  const judged: number[] = [];
  const judgements: string[] = [];
  inputs.forEach((input, index) => {
    const swift = storageField(input, expected[index] ?? "");
    const typescript = storageField(input, actual[index] ?? "");
    if (swift === null || typescript === null) return;
    judged.push(index);
    judgements.push(`same\t${swift}\t${typescript}`);
  });
  const verdicts = new Map<number, boolean>();
  callSwift(binary, judgements).forEach((verdict, position) => {
    const index = judged[position];
    if (index !== undefined) verdicts.set(index, verdict === "1");
  });
  return inputs.map((input, index) => {
    const swift = expected[index] ?? "missing";
    const typescript = actual[index] ?? "missing";
    const swiftStorage = storageField(input, swift);
    const typescriptStorage = storageField(input, typescript);
    if (swiftStorage === null || typescriptStorage === null) {
      const exact = swift === typescript;
      return { equal: exact, numbersRewritten: false, exact, expected: swift, actual: typescript };
    }
    const a = readEntries(swiftStorage);
    const b = readEntries(typescriptStorage);
    const sameHtml = input.op === "merge" || swift.split("\t")[1] === typescript.split("\t")[1];
    const sameKeys = sorted(a.map(([key]) => [key, ""] as const)) === sorted(b.map(([key]) => [key, ""] as const));
    const agreed = verdicts.get(index) === true && sameLiveStorage(new Map(a), new Map(b));
    const numbersRewritten = !agreed && sameKeys && sameAsDoubles(a, b);
    return {
      equal: sameHtml && sameKeys && (agreed || numbersRewritten),
      numbersRewritten,
      exact: sameHtml && sorted(a) === sorted(b),
      expected: swift,
      actual: typescript,
    };
  });
}

function readable(input: Case, output: string): string {
  if (output === SWIFT_CRASH) return output;
  if (input.op === "encode" || input.op === "decode") return unb64(output);
  if (input.op === "merge") return JSON.stringify(readEntries(output));
  if (input.op !== "parse") return output;
  const [kind = "", html = "", storage] = output.split("\t");
  return JSON.stringify([kind, unb64(html), ...(storage === undefined ? [] : [readEntries(storage)])]);
}

class Random {
  constructor(private state: number) {}

  next(): number {
    this.state = (this.state + 0x6d2b79f5) | 0;
    let mixed = Math.imul(this.state ^ (this.state >>> 15), 1 | this.state);
    mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
    return ((mixed ^ (mixed >>> 14)) >>> 0) / 4294967296;
  }

  below(limit: number): number {
    return Math.floor(this.next() * limit);
  }

  chance(probability: number): boolean {
    return this.next() < probability;
  }

  pick<T>(values: readonly [T, ...T[]] | readonly T[]): T {
    const value = values[this.below(values.length)];
    if (value === undefined) throw new Error("Pick from an empty list.");
    return value;
  }
}

type Tree = { raw: string } | { text: string } | Tree[] | Map<string, Tree>;

const STRINGS = [
  "",
  "a",
  "b",
  "true",
  "1",
  "note",
  "</script>",
  "<b>&amp;</b>",
  'a/b\\c"d',
  "line\nbreak\r\ttab",
  "\u0000\u0001\u001f\u007f",
  "é",
  "e\u0301",
  "Å",
  "Å",
  "ﬁ",
  "日本語",
  "😀👨\u200d👩\u200d👧",
  "\u2028\u2029",
  "a\ufeffbom",
  "\u200b",
  "\u0301alone",
  "__proto__",
];
const KEYS = [
  "a",
  "b",
  "A",
  "a10",
  "a9",
  "id",
  "_id",
  "uuid",
  "key",
  "",
  "é",
  "e\u0301",
  "__proto__",
  "constructor",
  "toString",
  "x/y",
  "<k>",
  "日",
  "😀",
  "hasOwnProperty",
  "dec",
  "rate",
];
const NUMBERS = [
  "0",
  "-0",
  "-0.0",
  "0.0",
  "1",
  "1.0",
  "1.00",
  "1e0",
  "10",
  "1e1",
  "-1",
  "0.1",
  "0.10",
  "0.30000000000000004",
  "0.3",
  "1e21",
  "1e22",
  "1000000000000000000000",
  "9007199254740991",
  "9007199254740992",
  "9007199254740993",
  "9007199254740993.0",
  "9007199254740992.0",
  "9223372036854775807",
  "9223372036854775808",
  "-9223372036854775808",
  "-9223372036854775809",
  "18446744073709551615",
  "18446744073709551616",
  "12345678901234567890123456789012345678901234567890",
  "100000000000000000001",
  "100000000000000000000",
  "1e20",
  "0.1234567890123456789",
  "0.12345678901234568",
  "1e15",
  "1e16",
  "1e17",
  "10000000000000000",
  "100000000000000000",
  "1.5",
  "1e-7",
  "0.0000001",
  "5e-324",
  "1e-400",
  "1.00000000000000000",
  "1.0000000000000000000001",
  "1e308",
  "1.7976931348623157e308",
  "1234567890123456.5",
  "1234567890123457.5",
  "12345678901234567890e0050",
  "12345678901234567890e+050",
  "12345678901234567890e-128",
  "0.123456789012345678e127",
  "0.10000000000000001",
  "0.100000000000000010",
  "340282366920938463463374607431768211455",
  "340282366920938463463374607431768211456",
];
const INVALID_NUMBERS = [
  "01",
  "+1",
  "1.",
  ".5",
  "1e",
  "1e+",
  "NaN",
  "Infinity",
  "1e400",
  "1e99999",
  "0e10000",
  "1e-1000",
  "--1",
  "1.5.5",
  "0x1",
  "-",
  "1e00005",
  "1e0005",
  "12345678901234567890e00050",
  "0.123456789012345678e-0050",
  "12345678901234567890e128",
];

function canonical(text: string): string {
  return text.normalize("NFC");
}

function randomNumber(random: Random): string {
  if (random.chance(0.5)) return random.pick(NUMBERS);
  const digits = (count: number) => Array.from({ length: count }, () => random.below(10)).join("");
  const whole = digits(1 + random.below(random.chance(0.2) ? 45 : 19)).replace(/^0+(?=.)/, "");
  const fraction = random.chance(0.5) ? `.${digits(1 + random.below(random.chance(0.2) ? 45 : 19))}` : "";
  const exponent = random.chance(0.2)
    ? `${random.pick(["e", "E"])}${random.pick(["", "+", "-"])}${random.below(120)}`
    : "";
  return `${random.chance(0.3) ? "-" : ""}${whole}${fraction}${exponent}`;
}

function randomString(random: Random): string {
  if (random.chance(0.8)) return random.pick(STRINGS);
  return Array.from({ length: random.below(4) }, () => random.pick(STRINGS)).join("");
}

function setUnique(map: Map<string, Tree>, key: string, value: Tree) {
  for (const existing of map.keys()) {
    if (existing !== key && canonical(existing) === canonical(key)) return;
  }
  map.set(key, value);
}

function randomScalar(random: Random): Tree {
  const kind = random.below(10);
  if (kind < 4) return { text: randomString(random) };
  if (kind < 8) return { raw: randomNumber(random) };
  return { raw: random.pick(["true", "false", "null"]) };
}

function randomTree(random: Random, depth: number): Tree {
  if (depth <= 0 || random.chance(0.35)) return randomScalar(random);
  const count = random.below(5);
  if (random.chance(0.5)) {
    const map = new Map<string, Tree>();
    for (let index = 0; index < count; index += 1) setUnique(map, random.pick(KEYS), randomTree(random, depth - 1));
    return map;
  }
  if (random.chance(0.6)) return randomRecords(random, depth);
  return Array.from({ length: count }, () => randomTree(random, depth - 1));
}

function randomRecords(random: Random, depth: number): Tree[] {
  const field = random.pick(["id", "_id", "uuid", "key"]);
  const ids = random.pick<Tree[]>([
    ["a", "b", "c", "d", "é"].map((text) => ({ text })),
    ["1", "2", "3", "4", "5"].map((raw) => ({ raw })),
    ["1", "2.5", "9007199254740993", "0.1", "1e16"].map((raw) => ({ raw })),
    [{ text: "1" }, { raw: "1" }, { raw: "true" }, { text: "e\u0301" }, { raw: "1.0" }],
  ]);
  return ids
    .filter(() => random.chance(0.7))
    .map((id) => {
      const record = new Map<string, Tree>([[field, id]]);
      for (let index = random.below(3); index > 0; index -= 1) {
        const key = random.pick(["dec", "rate", "note", "done"]);
        record.set(key, randomTree(random, depth - 2));
      }
      return record;
    });
}

function mutate(random: Random, tree: Tree, depth: number): Tree {
  if (random.chance(0.1)) return randomTree(random, depth);
  if (tree instanceof Map) {
    const next = new Map<string, Tree>();
    for (const [key, value] of tree) {
      if (random.chance(0.12)) continue;
      setUnique(next, key, random.chance(0.4) ? mutate(random, value, depth - 1) : value);
    }
    if (random.chance(0.4)) setUnique(next, random.pick(KEYS), randomTree(random, depth - 1));
    return next;
  }
  if (Array.isArray(tree)) {
    const next = tree
      .filter(() => !random.chance(0.15))
      .map((value) => (random.chance(0.3) ? mutate(random, value, depth - 1) : value));
    if (random.chance(0.4)) next.splice(random.below(next.length + 1), 0, randomTree(random, depth - 1));
    if (random.chance(0.15) && next.length) next.push(random.pick(next));
    if (random.chance(0.15)) next.reverse();
    return next;
  }
  return random.chance(0.5) ? randomScalar(random) : tree;
}

function quoteVariant(random: Random, text: string): string {
  const quoted = JSON.stringify(text);
  if (random.chance(0.15)) return quoted.replaceAll("/", "\\/");
  if (random.chance(0.15)) {
    return quoted.replace(/[\u0080-\uffff]/g, (unit) => `\\u${unit.charCodeAt(0).toString(16).padStart(4, "0")}`);
  }
  return quoted;
}

function writeTree(random: Random, tree: Tree): string {
  const space = () => (random.chance(0.1) ? random.pick([" ", "\n", "\t", "\r\n"]) : "");
  if (tree instanceof Map) {
    const entries = [...tree];
    if (random.chance(0.4)) entries.reverse();
    const body = entries.map(
      ([key, value]) => `${space()}${quoteVariant(random, key)}${space()}:${writeTree(random, value)}`,
    );
    return `${space()}{${body.join(",")}${space()}}${space()}`;
  }
  if (Array.isArray(tree)) return `${space()}[${tree.map((value) => writeTree(random, value)).join(",")}${space()}]`;
  return "raw" in tree ? tree.raw : quoteVariant(random, tree.text);
}

function damage(random: Random, text: string): string {
  const at = random.below(text.length + 1);
  const piece = random.pick([
    ",",
    ",,",
    "]",
    "}",
    "[",
    "{",
    '"',
    ":",
    "\\",
    "0",
    ".",
    "e",
    "-",
    " ",
    "\u00a0",
    "\ufeff",
    "x",
    "\\ud800",
    "\\u0041",
    "\u0001",
    "//",
    "null",
    ...INVALID_NUMBERS,
  ]);
  const cut = random.below(3);
  return text.slice(0, at) + (random.chance(0.6) ? piece : "") + text.slice(at + cut);
}

function randomText(random: Random, tree: Tree): string {
  const text = writeTree(random, tree);
  return random.chance(0.06) ? damage(random, text) : text;
}

function usable(text: string): boolean {
  return (
    !text.includes("\u0000") &&
    isWellFormed(text) &&
    !hasLeadingByteOrderMark(text) &&
    !hasDuplicateCanonicalKeys(text) &&
    !hasNegativeOverflow(text)
  );
}

function hasLeadingByteOrderMark(text: string): boolean {
  return /"(?:\ufeff|\\ufeff)/i.test(text);
}

function hasNegativeOverflow(text: string): boolean {
  for (const [source] of text.matchAll(/-[0-9.]+[eE][+]?[0-9]+/g))
    if (Number(source) === Number.NEGATIVE_INFINITY) return true;
  return false;
}

function hasDuplicateCanonicalKeys(text: string): boolean {
  let duplicate = false;
  try {
    JSON.parse(text, (_key, value: object | string | number | boolean | null) => {
      if (typeof value === "object" && value !== null && !Array.isArray(value)) {
        const keys = Object.keys(value);
        duplicate ||= new Set(keys.map(canonical)).size !== keys.length;
      }
      return value;
    });
  } catch {
    return /e\u0301|\\u0301/.test(text) && /é|\\u00e9/.test(text);
  }
  return duplicate;
}

function uniqueEntries(entries: Entries): Entries {
  const seen = new Set<string>();
  return entries.filter(([key]) => {
    const identity = canonical(key);
    if (seen.has(identity)) return false;
    seen.add(identity);
    return true;
  });
}

function randomMerge(random: Random): { base: Entries; local: Entries; remote: Entries } {
  const base: Entries = [];
  const local: Entries = [];
  const remote: Entries = [];
  for (let index = 1 + random.below(3); index > 0; index -= 1) {
    const key = random.pick(KEYS);
    const tree = randomTree(random, 4);
    const left = random.chance(0.8) ? mutate(random, tree, 3) : tree;
    const right = random.chance(0.8) ? mutate(random, random.chance(0.1) ? left : tree, 3) : tree;
    const alias = canonical(key) === "é" && random.chance(0.5) ? (key === "é" ? "e\u0301" : "é") : key;
    if (!random.chance(0.1)) base.push([key, randomText(random, tree)]);
    if (!random.chance(0.08)) local.push([alias, randomText(random, left)]);
    if (!random.chance(0.08)) remote.push([key, randomText(random, right)]);
  }
  if (random.chance(0.3)) {
    const key = random.pick(KEYS);
    base.push([key, randomString(random)]);
    local.push([key, randomString(random)]);
    remote.push([key, randomString(random)]);
  }
  return { base: uniqueEntries(base), local: uniqueEntries(local), remote: uniqueEntries(remote) };
}

function randomStorage(random: Random): Entries {
  const entries: Entries = [];
  for (let index = random.below(6); index > 0; index -= 1) {
    const key = random.chance(0.5) ? random.pick(KEYS) : randomPrintable(random);
    entries.push([key, random.chance(0.5) ? randomString(random) : writeTree(random, randomTree(random, 2))]);
  }
  return uniqueEntries(entries);
}

function randomPrintable(random: Random): string {
  return Array.from({ length: random.below(6) }, () =>
    random.pick([..." !#$%&'()*+,-./0123456789:;<=>?@ABYZ[]^_`abyz{|}~éÉñß日"]),
  ).join("");
}

const OPENERS = [
  '<script type="application/json" id="cloudsync-live-app">',
  "<script id='cloudsync-live-app' type='application/json'>",
  "<script id=cloudsync-live-app type=application/json>",
  '<SCRIPT TYPE="application/json" ID = "CloudSync-Live-App" data-x="1">',
  '<script\n  type="application/json"\r\n\tid="cloudsync-live-app"\n>',
  '<script type="application/json" id="cloudsync-live-app"/>',
  '<script\u0085id="cloudsync-live-app">',
  '<script\u00a0id=\u2003"cloudsync-live-app"\u3000>',
  '<ſcript id="cloudsync-live-app">',
  "<script id=\"cloudsync-live-app'>",
  '<script data-id="cloudsync-live-app">',
  '<script id="cloudsync-live-app-2">',
  '<scripts id="cloudsync-live-app">',
  '<script\u0301 id="cloudsync-live-app">',
  '<script- id="cloudsync-live-app">',
  '<script\ufeff id="cloudsync-live-app">',
  '<script x\ufeffid="cloudsync-live-app">',
  '<script type="application/json" id="cloudsync-live-app" ',
];
const CLOSERS = [
  "</script>",
  "</script>\n",
  "</script>\r\n",
  "</SCRIPT \n>\n",
  "</script\u00a0>",
  "</script",
  "",
  "</script x>\n",
];
const BEFORE = ["\n", "\r\n", "", "\n\n", " \t\n", "\r", "\n\r", "\u2028", "x", "\n<!-- other -->\n"];
const COMMENTS = [
  "<!-- CloudSync Live App 1 -->",
  "<!-- CloudSync Live App 1 -->",
  "<!-- CloudSync Live App 1 -->",
  "",
  "<!-- cloudsync live app 1 -->",
  "<!--CloudSync Live App 1-->",
];
const PAGES = [
  "",
  "<!doctype html>\n<p>Hi</p>",
  "<p>café 😀</p>\r\n<b>x</b>\r\n",
  "<script>if (a < b) {}</script>",
  '<script id="other">1</script>\n\n',
  "<p>e\u0301</p>",
];
const TAILS = [
  "",
  "",
  "",
  "\n",
  "\r\n",
  "\n\n",
  " \t ",
  "\u00a0",
  " \u0301",
  "\u0301",
  "\n\u0301",
  "\n<script>alert(1)</script>\n",
  "\r\n<p>tail</p>",
  "tail",
  "\n \u200b",
  "\ufeff",
  "\n\r\n\n",
  "\u2029 x",
];

function randomFile(random: Random): string {
  let text = random.pick(PAGES);
  for (let blocks = random.chance(0.2) ? 2 : 1; blocks > 0; blocks -= 1) {
    text += random.pick(BEFORE) + random.pick(COMMENTS) + random.pick(BEFORE);
    text += random.chance(0.7) ? OPENERS[random.below(5)] : random.pick(OPENERS);
    text += randomBlockJson(random) + (random.chance(0.75) ? "</script>\n" : random.pick(CLOSERS)) + random.pick(TAILS);
  }
  return random.chance(0.2) ? text.replace(/\r?\n/g, "\r\n") : text;
}

function randomBlockJson(random: Random): string {
  const root = new Map<string, Tree>();
  const version = random.pick([
    "1",
    "1",
    "1",
    "1",
    "1",
    "1.0",
    "0",
    "-3",
    "2",
    "1.5",
    "true",
    "false",
    "null",
    '"1"',
    "1e0",
    "1e18",
    "1e30",
    "-1e30",
    "18446744073709551615",
    "1.00000000000000000",
    "1.00000000000000001",
    "0.00000000000000000001",
    "-9223372036854775809",
    "[1]",
    "{}",
    "9223372036854775807",
    "2e0",
    "0.5",
    "-0.0",
    "-0.5",
  ]);
  if (!random.chance(0.05)) root.set("v", { raw: version });
  const storage = new Map<string, Tree>();
  for (let index = random.below(4); index > 0; index -= 1) {
    setUnique(storage, random.pick(KEYS), random.chance(0.6) ? { text: randomString(random) } : randomTree(random, 3));
  }
  if (!random.chance(0.05)) root.set("storage", random.chance(0.08) ? randomTree(random, 2) : storage);
  if (random.chance(0.1)) root.set("extra", randomTree(random, 2));
  let json = writeTree(random, random.chance(0.03) ? randomTree(random, 2) : root).replaceAll("<", "\\u003c");
  if (random.chance(0.12)) json = damage(random, json);
  if (random.chance(0.1))
    json =
      random.pick(["\n", "\u00a0", "\u200b", "\ufeff", "\u2028", "\u0085", " \u000b\u000c "]) +
      json +
      random.pick(["\n", "\u200b", "", "\u3000"]);
  return json;
}

const bytesOf = (...parts: (string | number[] | Uint8Array)[]) =>
  Buffer.concat(parts.map((part) => (typeof part === "string" ? Buffer.from(part, "utf8") : Buffer.from(part))));

const SINGLE_BYTE_CHARSETS = [
  "iso-8859-1",
  "latin1",
  "ISO_8859-1:1987",
  "us-ascii",
  "iso-8859-2",
  "iso-8859-3",
  "iso-8859-4",
  "iso-8859-5",
  "iso-8859-6",
  "iso-8859-7",
  "iso-8859-8",
  "iso-8859-9",
  "latin5",
  "iso-8859-10",
  "iso-8859-11",
  "iso-8859-13",
  "iso-8859-14",
  "iso-8859-15",
  "iso-8859-16",
  "windows-1250",
  "windows-1251",
  "windows-1252",
  "cp1252",
  "x-cp1252",
  "windows-1253",
  "windows-1254",
  "windows-1255",
  "windows-1256",
  "windows-1257",
  "windows-1258",
  "windows-874",
  "tis-620",
  "koi8-r",
  "koi8-u",
  "macintosh",
  "x-mac-cyrillic",
  "ibm866",
  "utf-8",
  "UTF8",
  "utf-16",
  "utf-16le",
  "utf-16be",
  "unknown-charset",
  "x-user-defined",
  "cyrillic",
];

function randomBytes(random: Random): Uint8Array {
  const run = (count: number, from: number, to: number) =>
    Array.from({ length: count }, () => from + random.below(to - from));
  const kind = random.below(10);
  if (kind === 0) return bytesOf([0xef, 0xbb, 0xbf], random.chance(0.5) ? run(random.below(12), 0, 256) : "café 😀");
  if (kind === 1 || kind === 2) {
    const text = Buffer.from(random.pick(["hé", "café 😀", "", "\ufeffx", "a\r\n"]), "utf16le");
    if (kind === 2) text.swap16();
    const extra = random.pick([[], [], [0x41], [0x00, 0xd8], [0xd8, 0x00], [0x41, 0x00]]);
    return bytesOf(kind === 1 ? [0xff, 0xfe] : [0xfe, 0xff], text, extra);
  }
  if (kind === 3) return bytesOf(random.pick(STRINGS), random.chance(0.5) ? run(random.below(6), 0, 256) : "x");
  if (kind === 4) return bytesOf(run(random.below(20), 0x20, 256));
  const name = random.pick(SINGLE_BYTE_CHARSETS);
  const meta = random.pick([
    `<meta charset="${name}">`,
    `<meta charset='${name.toUpperCase()}'>`,
    `<meta CharSet = ${name}>`,
    `<meta http-equiv=Content-Type content="text/html; charset=${name}">`,
    `<meta charset=" ${name} ">`,
  ]);
  const before = random.chance(0.1)
    ? `${"x".repeat(random.pick([4000, 4060, 4096]))}`
    : random.chance(0.2)
      ? [0xe9]
      : "";
  return bytesOf(
    before,
    meta,
    run(1 + random.below(8), random.chance(0.5) ? 0xa0 : 0x80, 256),
    random.chance(0.3) ? "z" : "",
  );
}

function* singleByteTables(): Generator<Uint8Array> {
  for (const name of SINGLE_BYTE_CHARSETS) {
    if (name.startsWith("utf")) continue;
    for (let byte = 0x80; byte < 0x100; byte += 1) yield bytesOf(`<meta charset=${name}>`, [byte], "z");
  }
}

const object = (value: string): Entries => [["k", value]];

function handPicked(): Case[] {
  const block = (json: string) => encodeLiveApp("<p>x</p>", new Map()).replace(/\{.*\}/, () => json);
  const deep = (open: string, close: string, count: number, inner: string) =>
    open.repeat(count) + inner + close.repeat(count);
  const parse = [
    "",
    "<p>plain</p>",
    block('{"storage":{"a":"1"},"v":1}'),
    block('{"storage":{"a":"1"}}'),
    block('{"v":1}'),
    block("[]"),
    block(""),
    block("null"),
    block('{"storage":{"a":"1"},"v":1,}'),
    block('{"storage":{"a":"1","a":"2"},"v":1}'),
    block(
      '{"storage":{"n":3,"t":true,"z":null,"o":{"a":[1,"b"]},"s":"x","f":0.1,"d":1.0,"big":12345678901234567890},"v":1}',
    ),
    block('{"storage":{"__proto__":"p","constructor":"c","toString":{"__proto__":{"a":1}}},"v":1}'),
    block('{"storage":{"":"empty","\\u0000":"nul","\\ud83d\\ude00":"pair"},"v":1}'),
    block('{"storage":{"a":"\\ud800"},"v":1}'),
    block('{"storage":{"a":"\\udc00\\ud800"},"v":1}'),
    block('{"storage":{"a":"\\uD83D\\u0041"},"v":1}'),
    ...[511, 512, 513, 514].flatMap((count) => [
      block(`{"storage":{"a":${deep("[", "]", count - 2, "")}},"v":1}`),
      block(`{"storage":{"a":${deep("[", "]", count - 2, "1")}},"v":1}`),
      block(`{"storage":{"a":${deep('{"b":', "}", count - 2, "{}")}},"v":1}`),
    ]),
    ...[...NUMBERS, ...INVALID_NUMBERS].map((number) => block(`{"storage":{"a":${number}},"v":1}`)),
    ...[...NUMBERS, ...INVALID_NUMBERS].map((number) => block(`{"storage":{},"v":${number}}`)),
    block('{"storage":{},"v":1}') + block('{"storage":{"b":"2"},"v":1}'),
    block('{"storage":{},"v":1}').replace("</script>", ""),
    ...OPENERS.flatMap((opener) => CLOSERS.map((closer) => `<p>${opener}{"storage":{"a":"b"},"v":1}${closer}`)),
    ...TAILS.map((tail) => `${block('{"storage":{},"v":1}')}${tail}`),
    ...BEFORE.flatMap((first) =>
      BEFORE.map((second) => `<p>${first}${COMMENTS[0]}${second}${OPENERS[0]}{"storage":{},"v":1}</script>\n`),
    ),
  ].filter((text) => !hasNegativeOverflow(text));
  const marker = 'id="cloudsync-live-state"';
  const docs = [
    marker,
    `x${marker}\u0301`,
    `\u0600${marker}`,
    `${marker}\u200d`,
    `\r\n${marker}\r\n`,
    marker.toUpperCase(),
    `${marker}\u0301 ${marker}`,
    "id='cloudsync-live-state'",
  ];
  const values = [
    "",
    "1",
    "true",
    '"a"',
    "{}",
    "[]",
    '{"a":1}',
    '{"a":1,"b":2}',
    '{"a":2}',
    '{"a":{"x":1}}',
    "[1]",
    "[1,2]",
    "[2,1]",
    "[1,1]",
    "[1,3]",
    '[{"id":1,"a":1}]',
    '[{"id":1,"a":2},{"id":2}]',
    '[{"id":2},{"id":1,"b":1}]',
    '[{"key":"x"},{"key":"y"}]',
    "null",
    "{bad",
    "é",
    "e\u0301",
  ];
  const merges: Case[] = [];
  for (const base of values) {
    for (const local of values) {
      for (const remote of values)
        merges.push({ op: "merge", base: object(base), local: object(local), remote: object(remote) });
    }
  }
  for (const a of values) {
    for (const b of values) {
      merges.push({ op: "merge", base: [], local: object(a), remote: object(b) });
      merges.push({ op: "merge", base: object(a), local: [], remote: object(b) });
      merges.push({ op: "merge", base: object(a), local: object(b), remote: [] });
      merges.push({ op: "same", a: object(a), b: object(b) });
    }
  }
  for (const a of NUMBERS) {
    for (const b of NUMBERS) {
      merges.push({ op: "same", a: object(a), b: object(b) });
      merges.push({ op: "merge", base: object("[]"), local: object(`[${a},"l"]`), remote: object(`[${b},"r"]`) });
      merges.push({
        op: "merge",
        base: object("[]"),
        local: object(`[{"id":${a},"l":1}]`),
        remote: object(`[{"id":${b},"r":1}]`),
      });
    }
  }
  return [
    { op: "limit" },
    ...parse.map((text): Case => ({ op: "parse", text })),
    ...parse.map((text): Case => ({ op: "is", text })),
    ...docs.map((text): Case => ({ op: "is", text })),
    ...[...singleByteTables()].map((bytes): Case => ({ op: "decode", bytes })),
    ...merges,
  ];
}

function randomCases(random: Random, scale: number): Case[] {
  const cases: Case[] = [];
  for (let index = 0; index < 4000 * scale; index += 1) {
    const text = randomFile(random);
    if (
      !text.includes("\u0000") &&
      !hasNegativeOverflow(text) &&
      !hasLeadingByteOrderMark(text) &&
      !hasBlockDuplicates(text)
    )
      cases.push({ op: "parse", text }, { op: "is", text });
  }
  for (let index = 0; index < 3000 * scale; index += 1)
    cases.push({ op: "encode", html: random.pick(PAGES), storage: randomStorage(random) });
  for (let index = 0; index < 4000 * scale; index += 1) cases.push({ op: "decode", bytes: randomBytes(random) });
  for (let index = 0; index < 12000 * scale; index += 1) {
    const { base, local, remote } = randomMerge(random);
    if ([...base, ...local, ...remote].every(([, value]) => usable(value))) {
      cases.push({ op: "merge", base, local, remote }, { op: "same", a: local, b: remote });
    }
  }
  for (let index = 0; index < 3000 * scale; index += 1) {
    const tree = randomTree(random, 4);
    const a = randomText(random, tree);
    const b = randomText(random, random.chance(0.6) ? tree : mutate(random, tree, 3));
    if (usable(a) && usable(b)) cases.push({ op: "same", a: object(a), b: object(b) });
  }
  for (let index = 0; index < 5000 * scale; index += 1) {
    const a = randomNumber(random);
    const b = random.chance(0.5) ? numberNear(random, a) : randomNumber(random);
    cases.push({ op: "same", a: object(a), b: object(b) });
    cases.push({ op: "merge", base: object("[]"), local: object(`[${a}]`), remote: object(`[${b}]`) });
    cases.push({
      op: "merge",
      base: object("[]"),
      local: object(`[{"id":${a},"l":1}]`),
      remote: object(`[{"id":${b},"r":1}]`),
    });
  }
  for (let index = 0; index < 500 * scale; index += 1) cases.push({ op: "size", storage: randomStorage(random) });
  return cases.filter(
    (input) => input.op !== "same" || [...input.a, ...input.b].every(([, value]) => !hasNegativeOverflow(value)),
  );
}

function hasBlockDuplicates(text: string): boolean {
  return /e\u0301|\\u0301/.test(text) && /é|\\u00e9/.test(text);
}

function numberNear(random: Random, source: string): string {
  if (random.chance(0.4))
    return /[.]/.test(source) && !/[eE]/.test(source) ? `${source}${"0".repeat(random.below(20))}` : source;
  const value = Number(source);
  if (!Number.isFinite(value)) return source;
  const text = random.pick([
    String(value),
    value.toPrecision(16),
    value.toPrecision(17),
    value.toPrecision(18),
    value.toPrecision(20),
  ]);
  return text.replace(/e\+/, "e");
}

const CANONICAL_TWINS: Case[] = [
  {
    op: "parse",
    text: encodeLiveApp(
      "<p>",
      new Map([
        ["é", "1"],
        ["e\u0301", "2"],
      ]),
    ),
  },
  { op: "merge", base: object("{}"), local: object('{"é":1,"e\u0301":2}'), remote: object('{"z":1}') },
];
const LEADING_BYTE_ORDER_MARKS: Case[] = [
  { op: "parse", text: encodeLiveApp("<p>", new Map([["a", "\ufeffbom"]])) },
  { op: "parse", text: encodeLiveApp("<p>", new Map([["\ufeffkey", "a"]])) },
  { op: "same", a: object('["bom"]'), b: object('["\ufeffbom"]') },
  {
    op: "merge",
    base: object('{"a":"bom"}'),
    local: object('{"a":"\ufeffbom","b":1}'),
    remote: object('{"a":"bom","c":1}'),
  },
];
const NUL_WIDE_TEXT: Case[] = [
  { op: "same", a: object("true"), b: object("t\u0000r\u0000u\u0000e\u0000") },
  { op: "same", a: object("[]"), b: object("[\u0000 \u0000]\u0000") },
];
const UNSUPPORTED_CHARSETS: Case[] = ["ibm437", "ibm850", "ibm852", "x-mac-greek", "x-mac-ce", "greek", "korean"].map(
  (name) => ({
    op: "decode",
    bytes: bytesOf(`<meta charset=${name}>`, [0x84, 0x94, 0xe1, 0xe9]),
  }),
);
const MULTI_BYTE_RARE: Case[] = [
  { op: "decode", bytes: bytesOf("<meta charset=shift_jis>", [0x93, 0xfa, 0x5c, 0x7e, 0x81, 0x60]) },
  { op: "decode", bytes: bytesOf("<meta charset=euc-jp>", [0xa1, 0xc1]) },
  { op: "decode", bytes: bytesOf("<meta charset=big5>", [0xa1, 0x45]) },
  { op: "decode", bytes: bytesOf("<meta charset=gb2312>", [0x81, 0x40]) },
];
const SWIFT_CRASHES: Case[] = [
  { op: "parse", text: encodeLiveApp("<p>", new Map()).replace(/\{.*\}/, '{"storage":{"a":-1e400},"v":1}') },
  { op: "merge", base: object("{}"), local: object('{"a":-1e400}'), remote: object('{"b":1}') },
];

const MULTI_BYTE_COMMON: Case[] = (
  [
    ["shift_jis", [0x93, 0xfa, 0x96, 0x7b, 0x8c, 0xea, 0xb1]],
    ["euc-jp", [0xc6, 0xfc, 0xcb, 0xdc, 0xb8, 0xec]],
    ["gbk", [0xd6, 0xd0, 0xce, 0xc4]],
    ["gb2312", [0xd6, 0xd0, 0xce, 0xc4]],
    ["gb18030", [0xd6, 0xd0, 0xce, 0xc4, 0x81, 0x30, 0x81, 0x30]],
    ["big5", [0xa4, 0xa4, 0xa4, 0xe5]],
    ["euc-kr", [0xc7, 0xd1, 0xb1, 0xdb]],
  ] satisfies [string, number[]][]
).map(([name, bytes]) => ({ op: "decode", bytes: bytesOf(`<meta charset=${name}>`, bytes) }));

async function compileDriver(directory: string, swiftFile: string): Promise<string> {
  const main = join(directory, "main.swift");
  const binary = join(directory, "driver");
  await writeFile(main, DRIVER);
  const architecture = process.arch === "arm64" ? "arm64" : "x86_64";
  const target = `${architecture}-apple-macosx15.0`;
  execFileSync(SWIFTC, ["-swift-version", "5", "-target", target, "-o", binary, main, swiftFile], { stdio: "inherit" });
  return binary;
}

function examples(inputs: Case[], outcomes: Outcome[], group: string): Difference[] {
  return inputs.flatMap((input, index) => {
    const outcome = outcomes[index];
    if (!outcome || outcome.equal) return [];
    return [{ group, input, swift: readable(input, outcome.expected), typescript: readable(input, outcome.actual) }];
  });
}

function checkGroup(binary: string, inputs: Case[], group: string) {
  const outcomes = compareOutputs(binary, inputs);
  const operations: Record<string, OpResult> = {};
  inputs.forEach((input, index) => {
    const result = operations[input.op] ?? {
      cases: 0,
      equal: 0,
      byteExact: 0,
      numbersRewrittenBySwift: 0,
      different: 0,
    };
    operations[input.op] = result;
    const outcome = outcomes[index];
    result.cases += 1;
    if (outcome?.equal) result.equal += 1;
    else result.different += 1;
    if (outcome?.exact) result.byteExact += 1;
    if (outcome?.numbersRewritten) result.numbersRewrittenBySwift += 1;
  });
  const differences = examples(inputs, outcomes, group);
  const rewritten = inputs.flatMap((input, index) => {
    const outcome = outcomes[index];
    if (!outcome?.numbersRewritten) return [];
    return [{ swift: readable(input, outcome.expected), typescript: readable(input, outcome.actual) }];
  });
  return {
    operations,
    numbersRewrittenBySwift: rewritten.slice(0, 3),
    differenceCount: differences.length,
    differences: differences.slice(0, MAX_LISTED),
  };
}

function lossyMerges(inputs: Case[]): { checked: number; lost: string[] } {
  const lost: string[] = [];
  let checked = 0;
  for (const input of inputs) {
    if (input.op !== "merge") continue;
    checked += 1;
    const merged = mergeLiveStorage(new Map(input.base), new Map(input.local), new Map(input.remote));
    const sources = new Set(numberTokens([...input.base, ...input.local, ...input.remote]));
    const invented = numberTokens(merged).filter((token) => !sources.has(token));
    if (invented.length) lost.push(JSON.stringify({ input, invented }));
  }
  return { checked, lost: lost.slice(0, MAX_LISTED) };
}

function numberTokens(entries: Iterable<readonly [string, string]>): string[] {
  const tokens: string[] = [];
  for (const [, value] of entries) {
    const outsideStrings = value.replace(/"(?:[^"\\]|\\.)*"/g, '""');
    for (const [token] of outsideStrings.matchAll(/-?[0-9][0-9.eE+-]*/g)) tokens.push(token);
  }
  return tokens;
}

function crashes(binary: string, input: Case): boolean {
  return callSwift(binary, [requestLine(input)])[0] === SWIFT_CRASH;
}

const reportText = <Report>(report: Report) => `${JSON.stringify(report, null, 2)}\n`;

async function writeReport(text: string) {
  await mkdir(OUT, { recursive: true });
  await writeFile(join(OUT, "report.json"), text);
  process.stdout.write(text);
}

async function main() {
  const swiftFile = process.argv[2] ?? process.env.LIVE_APP_FILE_SWIFT;
  const seed = Number(process.env.LIVE_APP_FILE_SEED ?? 20261202);
  const scale = Number(process.env.LIVE_APP_FILE_SCALE ?? 1);
  if (!swiftFile || !existsSync(swiftFile) || !existsSync(SWIFTC)) {
    const reason = !swiftFile
      ? "Give the path of LiveAppFile.swift as an argument or in LIVE_APP_FILE_SWIFT."
      : existsSync(swiftFile)
        ? `${SWIFTC} is not on this computer.`
        : "The LiveAppFile.swift path does not exist.";
    await writeReport(reportText({ skipped: true, reason }));
    return;
  }
  const directory = await mkdtemp(join(tmpdir(), "live-app-file-"));
  try {
    const binary = await compileDriver(directory, resolve(swiftFile));
    const picked = handPicked();
    const generated = randomCases(new Random(seed), scale);
    const strict = {
      handPicked: checkGroup(binary, picked, "handPicked"),
      random: checkGroup(binary, generated, "random"),
      multiByteCharsets: checkGroup(binary, MULTI_BYTE_COMMON, "multiByteCharsets"),
    };
    const known = {
      canonicalTwinKeys: checkGroup(binary, CANONICAL_TWINS, "canonicalTwinKeys"),
      leadingByteOrderMarks: checkGroup(binary, LEADING_BYTE_ORDER_MARKS, "leadingByteOrderMarks"),
      nulWideText: checkGroup(binary, NUL_WIDE_TEXT, "nulWideText"),
      unsupportedCharsets: checkGroup(binary, UNSUPPORTED_CHARSETS, "unsupportedCharsets"),
      rareMultiByteCharacters: checkGroup(binary, MULTI_BYTE_RARE, "rareMultiByteCharacters"),
    };
    const swiftCrashes = SWIFT_CRASHES.map((input) => ({
      input,
      swiftCrashes: crashes(binary, input),
      typescript: readable(input, runTypeScript(input)),
    }));
    const numbers = lossyMerges([...picked, ...generated]);
    const unexplained = Object.values(strict).reduce((total, group) => total + group.differenceCount, 0);
    const passed = unexplained === 0 && numbers.lost.length === 0;
    await writeReport(
      reportText({ skipped: false, passed, seed, scale, unexplained, strict, known, swiftCrashes, numbers }),
    );
    if (!passed) process.exitCode = 1;
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

await main();
