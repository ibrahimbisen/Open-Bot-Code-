// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/display-references.json from the real `displayMessageReferences` (delivery-content.ts) and
// `chatTagReferences` (chat-tag-references.ts). The real home directory becomes /home/tester in the fixture. Run from the repo root:
//   bun crates/runtime/tools/record-display-references.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { chatTagReferences } from "@codebot/contracts/chat-tag-references";
import { displayMessageReferences } from "../../../src/backend/agent/delivery-content";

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
const pick = <T>(r: () => number, list: readonly T[]): T => list[Math.floor(r() * list.length)] as T;
const enc = (v: string) => encodeURIComponent(v).replace(/[!'()*]/gu, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);

const SECRETS = ["sk-ant-api03-" + "x".repeat(40), "password=hunter2", "ghp_" + "G".repeat(36), "Bearer abcdefghijklmnop"];
const NAMES = ["Ann", "Bob the builder", "日本語", "emoji \u{1F600} name", "", "x".repeat(100), "  spaced  name  ", 'has "quotes"', "tab\there", "a  b   c", "Ünï"];
const URLS = ["https://www.example.com/a/b/", "http://Example.ORG:8080/p?q=1", "HTTPS://WWW.UPPER.COM/", "ftp://x.y/z", "about:blank", "", "https://example.com/" + "p".repeat(100), `https://example.com/?token=${SECRETS[2]}`, "https://www.\u{212a}elvin.example/", "chrome://settings/"];
const STATES = ["working", "queued", "done", "failed", "stopped", "idle", null];
const DETAILS = [null, "", "all good", `failed with ${SECRETS[0]}`, "long ".repeat(100), "line one\nline two\n\n", 'say "hi"'];
const WORDS = ["hello", "Please look at", "and then", "\n", "\n\n", "\r\n", "  ", "ünï", "\u{1F600}", "…", "x"];

const ATTACHMENTS = [
  { id: "att1", name: "report.pdf" },
  { id: "att2", name: "image one.png" },
  { id: "att3", name: "" },
  { id: "att2", name: "second wins.png" },
];

function tag(r: () => number, kind: string): string {
  const name = pick(r, NAMES) || "n";
  const id = pick(r, ["a1", "b2", "c3", "id with space", "weird)id", "ünï", "d4"]);
  const safe = (v: string) => !/[\]\r\n]/u.test(v) && v.length > 0;
  if (r() < 0.25 || !safe(name) || /[)\r\n]/u.test(id)) return `@[${enc(name)}](${kind}+uri:${enc(id)})`;
  return `@[${name}](${kind}:${id})`;
}
function fileQuoteId(r: () => number): string {
  return pick(r, [
    "workspace-file:src/a.ts", "workspace-file:src/a.ts#L3", "workspace-file:src/a.ts#L3-9", "workspace-file:src/a.ts#L9-3",
    "shared-file:docs/x.md#L1-1", "shared-file:docs/x.md#L0", "attachment-file:att1/report.pdf", "attachment-file:att1/report.pdf#L2-4",
    "attachment-file:noslash", "attachment-file:/lead", "attachment-file:trail/", "workspace-file:with`tick.ts", "workspace-file:a#Lx",
    "workspace-file:a.ts#L12345678901234567890", "workspace-file:a.ts#L2-12345678901234567890", "other-file:x", "workspace-file:", "plain",
  ]);
}
function quoteTag(r: () => number): string {
  const body = pick(r, ["one line", "two\nlines", "crlf\r\nlines", "with\n\nblank", "  padded  ", "\n", "", "a\r\n\r\nb", "x".repeat(50), "日本語\n\u{1F600}"]);
  const name = body.length === 0 || /[[\]\\`<\r\n]/u.test(body) || r() < 0.5 ? null : body;
  const id = r() < 0.7 ? fileQuoteId(r) : pick(r, ["quote1", "q 2"]);
  return `@[${enc(name ?? body)}](quote+uri:${enc(id)})`;
}
function chunk(r: () => number): string {
  const k = r();
  if (k < 0.12) return tag(r, "agent");
  if (k < 0.18) return tag(r, "skill");
  if (k < 0.22) return tag(r, "mcp");
  if (k < 0.34) return tag(r, "tab");
  if (k < 0.46) return tag(r, "thread");
  if (k < 0.58) return quoteTag(r);
  if (k < 0.66) return `@[${pick(r, ["file.png", "a b", "x"])}](attachment:${pick(r, ["att1", "att2", "att3", "unknown"])})`;
  if (k < 0.7) return `@[${pick(r, NAMES) || "s"}](skill:home:${pick(r, ["my-skill", "..", ".", "", "a/b", "ok_slug"])})`;
  if (k < 0.73) return pick(r, ["@[broken](agent:", "@[](agent:x)", "@[a](bogus:x)", "@[a](agent:x\n)", "@[a](tab+uri:%E0%A4%A)", "@[%ZZ](agent+uri:%ZZ)", "@[a](agent+uri:%C3)"]);
  return pick(r, WORDS);
}

const cases: any[] = [];
for (let seed = 1; seed <= 600; seed++) {
  const r = rng(seed * 977);
  let text = "";
  const n = Math.floor(r() * 7);
  for (let i = 0; i < n; i++) text += chunk(r) + pick(r, ["", " ", "\n", "\n\n", "\r\n", "  \n", " and "]);
  if (r() < 0.2) text = pick(r, ["\n\n", "  ", "\n"]) + text + pick(r, ["\n\n", "   ", ""]);
  const agentNames: Record<string, string> = {};
  for (const id of ["a1", "b2", "c3", "d4"]) if (r() < 0.6) agentNames[id] = pick(r, NAMES);
  const tags = r() < 0.2 ? undefined : {
    tabs: Object.fromEntries(["a1", "b2", "c3", "id with space", "d4"].map((id) => [id, r() < 0.25 ? null : { title: pick(r, [...NAMES, `${SECRETS[1]} page`]), url: pick(r, URLS) }])),
    threads: Object.fromEntries(["a1", "b2", "c3", "id with space", "d4", "ünï"].map((id) => [id, r() < 0.25 ? null : { title: pick(r, NAMES), state: pick(r, STATES), detail: pick(r, DETAILS) }])),
  };
  const fileHeadings = r() < 0.75;
  const attachments = ATTACHMENTS.filter(() => r() < 0.7);
  const tagsSource = tags === undefined ? undefined : {
    tab: (id: string) => (tags.tabs as any)[id] ?? null,
    thread: (id: string) => (tags.threads as any)[id] ?? null,
  };
  const result = displayMessageReferences(text, attachments, new Map(Object.entries(agentNames)), { fileHeadings, tags: tagsSource });
  if (!result.isWellFormed()) continue;
  cases.push({ input: { text, attachments, agentNames, fileHeadings, ...(tags === undefined ? {} : { tags }), home: "/home/tester", windows: false }, result });
}

const refs: any[] = [];
for (let seed = 1; seed <= 150; seed++) {
  const r = rng(40000 + seed);
  let text = "";
  const n = Math.floor(r() * 6);
  for (let i = 0; i < n; i++) text += chunk(r) + pick(r, ["", " ", "\n", "日本"]);
  const list = chatTagReferences(text);
  if (!JSON.stringify(list).length) continue;
  refs.push({ input: { text }, result: list });
}

writeFileSync(join(out, "display-references.json"), `${JSON.stringify({ cases, refs }).split(homedir()).join("/home/tester")}\n`);
console.log(`display-references: ${cases.length} cases, ${refs.length} ref lists`);
