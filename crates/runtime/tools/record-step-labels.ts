// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/step-labels.json from the real stepLabel(). The real home directory is used while recording and
// replaced by /home/tester in the written file, so that the fixture holds no real path. Secret-bearing items (made-up keys, tokens, passwords, credential URLs) are part of the set; the real
// redactText runs inside quote().
// // included: the Rust port redacts with its own port of redactText (crates/runtime/src/redaction.rs). Run from the repo root:
//   bun crates/runtime/tools/record-step-labels.ts
import { homedir } from "node:os";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { stepLabel } from "../../../src/backend/agent/step-labels";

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

const HOME = homedir();
const SECRET_TEXTS = ["sk-ant-api03-" + "x".repeat(40), "password=hunter2", "token: ghp_" + "G".repeat(36), "https://user:pw12345@host.example/a", "Bearer abcdefghijklmnop", "a@example.com", "AKIA" + "A".repeat(16), "api_key=abc123 and more"];
const programs = ["ls", "cat", "rg", "grep", "du", "df", "ps", "git", "curl", "wget", "node", "python3", "cd", "export", "find", "sed", "tree", "npm", "LS", "Cd", "$x", "{", "bun", "head", "pwd"];
const args = [...SECRET_TEXTS.map((t) => `${t.replace(/ /g, "_")}`), "--password=hunter2", "https://user:pw12345@host.example/a", "-la", "src/main.ts", "/etc/hosts", "./a.txt", "--flag", "status", "log", "push", "https://example.com/x", "http://Example.ORG:8080/p", "ftp://x.y/z", "'quoted arg'", '"dq.txt"', `${HOME}`, `${HOME}/docs/readme.md`, "x", "-", "a/b/c/", "ünï.txt", "https://[::1]:3000/", "'https://sq.example.net/a'", "very-long-" + "n".repeat(70) + ".txt", "\u{1F600}.md"];
const prefixes = ["TOKEN=sk-" + "k".repeat(30) + " ", "curl -H 'Authorization: Bearer abcdefghijkl' ", "", "", "sudo ", "time ", "FOO=1 ", "env A=b ", "nice -n 5 ", "cd /tmp && ", "export X=1; ", "bash -c '", 'sh -lc "', "/bin/zsh -c ", "dash -c ", "$env:X=1; ", "{ ", "nohup ", "timeout 5 "];
const joins = [" | ", " && ", " ; ", " || ", "\n", " | head -5"];
const commandText = (r: () => number) => {
  let s = pick(r, prefixes);
  const n = 1 + Math.floor(r() * 2);
  for (let i = 0; i < n; i++) {
    s += pick(r, programs);
    for (let k = Math.floor(r() * 3); k > 0; k--) s += ` ${pick(r, args)}`;
    if (i < n - 1) s += pick(r, joins);
  }
  return pick(r, ["", "", "  ", "'", '"']) === "" ? s : s;
};
const texts = [...SECRET_TEXTS, "react hooks", "a".repeat(60), "  padded  ", "q\u{1F600}", "日本語の検索", "x".repeat(47), "x".repeat(48), "x".repeat(49), "“curly”", ""];
const names = ["Read", "read", "WebSearch", "websearch", "grep", "Glob", "bash", "tool_call", "mcp__codebot__tool_call", "other", ""];
const types = ["commandExecution", "toolCall", "webSearch", "WebSearch", "dynamicToolCall", "mcpToolCall", "message", "fileChange"];

const maybe = <T>(r: () => number, p: number, v: () => T): T | undefined => (r() < p ? v() : undefined);
function makeItem(r: () => number): any {
  const item: any = { type: pick(r, types) };
  const set = (k: string, v: any) => v !== undefined && (item[k] = v);
  set("name", maybe(r, 0.5, () => pick(r, names)));
  set("tool", maybe(r, 0.2, () => pick(r, names)));
  set("query", maybe(r, 0.3, () => pick(r, texts)));
  set("pattern", maybe(r, 0.15, () => pick(r, texts)));
  set("url", maybe(r, 0.2, () => pick(r, ["https://example.com/a", "http://sub.host.io:81/", "ftp://nope", "not a url", "'https://q.example/'", "", 'https://x.y"', "HTTPS://UPPER.COM", "https://xn--bcher-kva.example", "https://bücher.example/", "https://[::1]/", "https://1.2.3.4:5/"])));
  set("path", maybe(r, 0.3, () => pick(r, [`${HOME}/src/a.ts`, "/etc/x", "rel/file.md", "'/q/file'", "/", "", "dir/", `${HOME}`, `${HOME}/`, "~/x"])));
  set("command", maybe(r, 0.4, () => commandText(r)));
  set("toolKind", maybe(r, 0.3, () => pick(r, ["execute", "read", ""])));
  if (r() < 0.25) {
    const a: any = {};
    set.call(null, "x", undefined);
    if (r() < 0.6) a.command = pick(r, [commandText(r), ["ls", "-la", "x"], [], ["a", 1], 5, null]);
    if (r() < 0.3) a.cmd = pick(r, [commandText(r), ["git", "status"]]);
    if (r() < 0.4) a.name = pick(r, ["codebot.web_search", "mcp__codebot__web_search", " codebot__web_search ", "other__x", "web_search"]);
    if (r() < 0.2) a.tool = "codebot.web_search";
    if (r() < 0.5) a.arguments = { query: pick(r, texts) };
    item.arguments = a;
  }
  if (r() < 0.3) {
    const actions: any[] = [];
    for (let k = Math.floor(r() * 3); k > 0; k--) {
      const a: any = {};
      if (r() < 0.9) a.type = pick(r, ["read", "listFiles", "search", "unknown", 5]);
      if (r() < 0.6) a.path = pick(r, [`${HOME}/x/y.txt`, `${HOME}`, "/tmp/z", "rel", "", "'/q/p'"]);
      if (r() < 0.5) a.name = pick(r, ["file.rs", "", "dir/other.txt", "'sq.txt'"]);
      if (r() < 0.5) a.query = pick(r, texts);
      actions.push(r() < 0.1 ? pick(r, [null, 5, "s", [1]]) : a);
    }
    item.commandActions = actions;
  }
  return item;
}

const cases: any[] = [];
let skipped = 0;
for (let seed = 1; seed <= 3000 && cases.length < 2400; seed++) {
  const r = rng(seed * 13);
  const item = makeItem(r);
  cases.push({ item, result: stepLabel(item) });
}
const labels = new Set(cases.map((c) => c.result));
writeFileSync(join(out, "step-labels.json"), `${JSON.stringify({ home: "/home/tester", cases }).split(HOME).join("/home/tester").split(HOME.split("/").pop()!).join("tester")}\n`);
console.log(JSON.stringify({ cases: cases.length, skipped, distinct: labels.size, nulls: cases.filter((c) => c.result === null).length }));
