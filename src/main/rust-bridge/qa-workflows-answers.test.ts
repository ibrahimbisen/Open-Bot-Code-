// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the tests read JSON replies of the Rust helpers and pass partial fakes.
// QA (QA-WT): answer fields, templates and checks. The TypeScript originals (`packages/contracts/src/ipc-workflow-answers.ts`,
// `src/backend/workflows/workflow-answers.ts`) run here on V8 (the engine the app ships); the existing fixtures were
// recorded with Bun (JavaScriptCore). The Rust port (`crates/workflows/src/answers.rs`) answers through the real
// `workflows-probe` (`workflows:answers.call`). Inputs are seeded random texts over an alphabet of the characters that
// usually break ports: JS white space (and U+0085, which is not), case-fold specials, astral characters, quotes.
import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { existsSync, writeFileSync } from "node:fs";
import { StringDecoder } from "node:string_decoder";
import { afterAll, describe, expect, it } from "vitest";
import {
  checkWorkflowAnswer,
  fillWorkflowTemplate,
  lastJsonObject,
  parseWorkflowAnswerSpec,
  parseWorkflowCheck,
  workflowCheckPasses,
  workflowTemplateNames,
} from "../../../packages/contracts/src/ipc-workflow-answers";
import { readAnswer } from "../../backend/workflows/workflow-answers";
import { resolveWorkflowsProbeBinary } from "./workflows";

/**
 * The probe on JSON lines split at "\n" only, like the app's core connection (`RustBridgeClient`). Not
 * `RustWorkflowsClient`: node:readline also ends a line at U+2028 and U+2029, so a reply with one never settles there
 * (see qa-workflows-framing.test.ts). A probe that stops (a panic ends the probe; codebot-core answers "The endpoint
 * panicked." instead) fails its open requests with "The workflows helper stopped." and the next request starts a new one.
 */
class LineClient {
  #child: ChildProcessWithoutNullStreams | undefined;
  readonly #pending = new Map<number, { resolve: (value: unknown) => void; reject: (error: Error) => void }>();
  #nextId = 1;

  constructor(readonly binary: string) {}

  #start(): ChildProcessWithoutNullStreams {
    const child = spawn(this.binary, [], { stdio: ["pipe", "pipe", "pipe"] });
    child.stderr.resume();
    child.stdin.on("error", () => {});
    const decoder = new StringDecoder("utf8");
    let buffer = "";
    child.stdout.on("data", (chunk: Buffer) => {
      buffer += decoder.write(chunk);
      for (let end = buffer.indexOf("\n"); end >= 0; end = buffer.indexOf("\n")) {
        const line = buffer.slice(0, end);
        buffer = buffer.slice(end + 1);
        const message = JSON.parse(line) as { id: number; result?: unknown; error?: { message: string } };
        const pending = this.#pending.get(message.id);
        this.#pending.delete(message.id);
        if (message.error) pending?.reject(new Error(message.error.message));
        else pending?.resolve(message.result);
      }
    });
    child.once("exit", () => {
      if (this.#child === child) this.#child = undefined;
      for (const [, pending] of this.#pending) pending.reject(new Error("The workflows helper stopped."));
      this.#pending.clear();
    });
    return child;
  }

  request(method: string, params: unknown): Promise<unknown> {
    this.#child ??= this.#start();
    const child = this.#child;
    const id = this.#nextId++;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { resolve, reject });
      child.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
    });
  }

  stop(): void {
    this.#child?.kill();
  }
}

const probe = resolveWorkflowsProbeBinary();
let client: LineClient | undefined;
const rpc = () => {
  client ??= new LineClient(probe);
  return client;
};
afterAll(() => client?.stop());

// biome-ignore lint/suspicious/noExplicitAny: JSON in and out.
type Any = any;
const call = (fn: string, args: Any) => rpc().request("workflows:answers.call", { fn, args });

let seed = 0x5eed;
const rnd = () => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return seed / 2 ** 32;
};
const pick = <T>(list: readonly T[]): T => list[Math.floor(rnd() * list.length)] as T;

const PIECES = [
  "a",
  "b",
  "x",
  "title",
  "count",
  "Tags",
  "urgent",
  "_n",
  "ſ",
  "\u212a",
  "İ",
  "ı",
  "ß",
  "ẞ",
  "Σ",
  "ς",
  "\u212b",
  "ﬀ",
  " ",
  "  ",
  "\t",
  "\n",
  "\r\n",
  "\u00a0",
  "\u2028",
  "\u3000",
  "\ufeff",
  "\u0085",
  "\u180e",
  "\u200b",
  '"',
  "'",
  "=",
  "==",
  "!=",
  ">",
  ">=",
  "<",
  "<=",
  "!",
  "{",
  "}",
  "{{",
  "}}",
  ":",
  ";",
  "|",
  ",",
  "?",
  "\\",
  " or ",
  " OR ",
  " and ",
  " AnD ",
  " is ",
  " IS NOT ",
  " is not ",
  " contains ",
  " CONTAINS ",
  "not ",
  "NOT\t",
  " iſ ",
  " containſ ",
  " ıs ",
  "1",
  "2.5",
  "-3",
  "0x10",
  "1e3",
  " 7 ",
  "\u{1F600}",
  "\u{1D400}",
  "e\u0301",
  "İ",
];
const randomText = (max: number) => Array.from({ length: 1 + Math.floor(rnd() * max) }, () => pick(PIECES)).join("");

async function compare(fn: string, args: Any, ts: () => unknown, rows: unknown[]) {
  let left: unknown;
  try {
    left = { ok: ts() ?? null };
  } catch (error) {
    left = { error: (error as Error).message };
  }
  let right: unknown;
  try {
    right = { ok: await call(fn, args) };
  } catch (error) {
    right = { error: (error as Error).message };
  }
  if (JSON.stringify(left) !== JSON.stringify(right)) rows.push({ fn, args, ts: left, rust: right });
}

const fieldJson = (field: Any) => ({
  name: field.name,
  type: field.type,
  labels: [...field.labels],
  optional: field.optional,
});

describe.skipIf(!existsSync(probe))("QA answers: TS on V8 vs Rust", () => {
  it("fuzz: specs, checks, templates, values and replies", async () => {
    const rows: unknown[] = [];
    for (let i = 0; i < 400; i += 1) {
      const text = randomText(12);
      await compare("parseCheck", { text }, () => parseWorkflowCheck(text), rows);
      const spec = randomText(10);
      await compare(
        "parseSpec",
        { text: spec },
        () => {
          const parsed = parseWorkflowAnswerSpec(spec);
          return { fields: parsed.fields.map(fieldJson), problems: parsed.problems };
        },
        rows,
      );
      const template = randomText(10);
      const values: Array<[string, string]> = [
        ["title", randomText(3)],
        ["a", "$&$1$$"],
        ["ſ", "fold"],
      ];
      await compare("fill", { text: template, values }, () => fillWorkflowTemplate(template, new Map(values)), rows);
      await compare("templateNames", { text: template }, () => workflowTemplateNames(template), rows);
    }
    // Checks against answers: fields of every type, texts with case-fold specials.
    const fields = parseWorkflowAnswerSpec(
      "title: text; count: number; n: integer; ok: yes/no; tags: list; pick: one of ẞig, small, ſtraße",
    ).fields.map(fieldJson);
    const checks = [
      "title = straße",
      "title = STRASSE",
      "title is İstanbul",
      "title contains ı",
      "title contains İ",
      "title = ΣΑΣ",
      "title = σας",
      "title = ﬀ",
      "title = FF",
      "pick = ẞIG",
      "pick = ßig",
      "pick = ſtraße",
      "tags contains ſ",
      "tags = k",
      "tags = \u212a",
      "count = 0x10",
      "count = 1e1",
      "count > -Infinity",
      "count = 16.0",
      "count >= ' 16 '",
      "n = 9007199254740993",
      "ok = YES",
      "ok is not no",
      "title iſ x",
      "title containſ x",
      "ſ",
      "not ſ",
      "\u212a = 1",
      "title = İ",
      "title = i̇",
      "count < 1e400",
      "count = 1_6",
      "title contains \u0085",
      "title = 'quoted' or count > 3 and ok",
      'title = "a or b" and n',
      "tags > 1",
      "tags = 2",
    ];
    const answers: Any[] = [
      { title: "STRAẞE", count: 16, n: 9007199254740992, ok: true, tags: ["ſ", "K", "\u212a"], pick: "ẞig" },
      { title: "İstanbul", count: -0, n: 0, ok: false, tags: [], pick: "small" },
      { title: "ΣΑΣ", count: 1e21, n: 3, ok: true, tags: ["x"], pick: "ſtraße" },
      { title: "ﬀ", count: 0.1, tags: ["a", "b", "c"] },
      { title: " İ ", count: 10 },
      { title: "x\u0085", count: 16 },
    ];
    for (const check of checks) {
      for (const answer of answers) {
        const parsed = parseWorkflowCheck(check);
        if (!parsed) {
          await compare("parseCheck", { text: check }, () => parsed, rows);
          continue;
        }
        await compare("checkPasses", { check, answer }, () => workflowCheckPasses(parsed, answer), rows);
      }
    }
    // Reading replies: the value check with case-fold specials and number texts.
    const replies = [
      '{"title":" ﬀ ","count":"0x10","n":"9007199254740993","ok":"YES","tags":["K"],"pick":"SMALL"}',
      '{"title":1e21,"count":" 1e3 ","n":"1.0","ok":"İ","tags":[1e-7, -0],"pick":"ſTRASSE"}',
      '{"pick":"ẞIG","title":"x","count":1,"n":1,"ok":true,"tags":["a"]}',
      '{"pick":"ssig","title":"x","count":".5","n":"+1","ok":"no","tags":[" "]}',
      '{"TITLE":"x","title":"y","2":1,"1":2,"count":3,"n":4,"ok":true,"tags":["t"],"pick":"small"}',
      'text {"a": "\\u00e9", "title": "é"} {"title": "last", "count": 2, "n": 2, "ok": false, "tags": [], "pick": "small"}',
    ];
    for (const reply of replies) {
      await compare(
        "readAnswer",
        { fields, text: reply },
        () => {
          return readAnswer(fields as Any, reply);
        },
        rows,
      );
      await compare("lastJsonObject", { text: reply }, () => lastJsonObject(reply), rows);
      for (const extraKeys of ["refuse", "refuseMiscased", "ignore"]) {
        const value = lastJsonObject(reply);
        await compare(
          "check",
          { fields, value, extraKeys },
          () => {
            const result = checkWorkflowAnswer(fields as Any, value, extraKeys as Any);
            return { answer: result.answer, problems: result.problems };
          },
          rows,
        );
      }
    }
    if (process.env.QA_ANSWERS_OUT) writeFileSync(process.env.QA_ANSWERS_OUT, JSON.stringify(rows, null, 1));
    // QA bug #10: the probe panics on a check whose compared value starts or ends with a non-ASCII character (8 random
    // checks, 42 check and answer pairs of this seed). Those comparisons are counted here; every other one must match.
    const stopped = rows.filter((row) => JSON.stringify(row).includes("The workflows helper stopped."));
    expect(rows.filter((row) => !stopped.includes(row))).toEqual([]);
    expect(stopped.length).toBe(50); // 0 once QA bug #10 is fixed
  }, 600_000);

  it("checks whose values are ASCII (control)", async () => {
    const rows: unknown[] = [];
    for (const text of ["title = cafe", "title is 'x y'", "tags contains a or count > 2"])
      await compare("parseCheck", { text }, () => parseWorkflowCheck(text), rows);
    expect(rows).toEqual([]);
  });

  // QA bug #10: `unquote` (crates/workflows/src/answers.rs) slices `&value[1..value.len() - 1]` before it looks at the
  // quotes, so a value that starts or ends with a character of more than one UTF-8 byte panics ("byte index is not a
  // char boundary"). The engine plan reads node checks with it (`plan.rs`), so such a check fails the Rust plan.
  it.fails("checks whose values start or end with a non-ASCII character", async () => {
    const rows: unknown[] = [];
    for (const text of ["title = café", "title is ſtraße", "title contains 😀", "title = é", "title = 'x' or pick = ü"])
      await compare("parseCheck", { text }, () => parseWorkflowCheck(text), rows);
    expect(rows).toEqual([]);
  });
});
