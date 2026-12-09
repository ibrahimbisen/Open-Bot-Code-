// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/redaction.json from the real redactText / redactSecrets / containsSecret / redactPostText /
// redactValue / toSecretSafeValue of packages/logging. All secrets below are made-up strings in real key formats.
// Stage 1 runs with nothing registered; stage 2 is an ordered session that registers secrets / public values and redacts
// (the TS registry is process-global and cannot be reset, so the order matters). Run from the repo root:
//   bun crates/runtime/tools/record-redaction.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  containsSecret,
  redactPostText,
  redactSecrets,
  redactText,
  redactValue,
  registerPublicValues,
  registerSecretValues,
  toSecretSafeValue,
} from "@codebot/logging";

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

const b = (n: number, ch = "a") => ch.repeat(n);
const SECRETS = [
  "sk-ant-api03-" + b(40, "x") + "AB", "sk-" + b(32, "k"), "sk_live_" + b(24, "z"), "xai-" + b(30, "q"), "ghp_" + b(36, "G"), "gho_" + b(36, "o"),
  "github_pat_" + b(40, "p") + "_" + b(20, "r"), "AKIA" + b(16, "A").toUpperCase(), "ASIA" + "B".repeat(16), "xoxb-123456789012-abcdefghijkl", "xapp-1-A0123-456-" + b(20, "e"),
  "glpat-" + b(20, "l"), "rk_live_" + b(20, "m"), "whsec_" + b(24, "w"), "AIza" + b(35, "I"), "npm_" + b(36, "n"), "hf_" + b(34, "h"), "gsk_" + b(40, "s"),
  "ya29." + b(40, "y"), "GOCSPX-" + b(28, "c"), "123456789:" + b(35, "T"), "bot123456789:" + b(35, "U"),
  "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.sig-abc_123", "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.",
  "Bearer abcdefghijklmnop12345", "bearer  tok_ABCDEFGH1234", "Basic dXNlcjpwYXNzd29yZA==",
  "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEAxyz123456789\n-----END RSA PRIVATE KEY-----",
  "-----BEGIN PRIVATE KEY-----\\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC\\n-----END PRIVATE KEY-----", "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmU",
  "https://hooks.slack.com/services/T000/B000/XXXXXXXX", "https://discord.com/api/webhooks/123456/abcDEF_token-xyz", "https://discordapp.com/api/v10/webhooks/1/2",
  "https://user:hunter2pass@example.com/path", "postgres://admin:s3cr3t@db.internal:5432/app", "ftp://u:p@host", "https://example.com/?key=abcd1234efgh&x=1", "https://api.test/v1?code=12345678&state=a", "https://x.y/z?sig=deadbeef9999",
  "Cookie: session=abc123def456; theme=dark", 'cookie: "sid=xyz987"; Path=/', "Set-Cookie: id=1234567890abcdef",
  "Authorization: Bearer abcdefghijklmnop", "authorization: Token abcdefgh12345", "Authorization=Basic dXNlcjpwYXNz",
  "password=hunter2", 'password: "p@ss word"', "PASSWORD='quoted pass'", "api_key=abc123", "API-KEY: abc123", "apikey = abc", "client_secret: s3cr3t,", "my_token=zzz;", "x-auth-token: tok123",
  "private_key=MIIE", "signing-key: abc", "refresh_token='r1'", "db_password=secret)", "SECRET_ACCESS_KEY=abc/def+ghi==", "passphrase=correct horse",
  "alice@example.com", "bob.smith+tag@sub.example.co.uk", "a@b.c", "not an email @ here",
];
const PLAIN = ["hello world", "", "no secrets here, just text", "the key is under the mat", "keys: 3", "token count: 12", "password reset flow", "https://example.com/page?q=1", "sk-short", "ghp_short", "see https://github.com/org/repo", "日本語 text", "email me at x", "a=b&key=1", "?key=short"];
const JSONS = [
  '{"password":"abc","user":"x"}', '{"a":1,"b":[1,2,{"token":"t"}]}', '[{"name":"api_key","value":"vvv"}]', '{"headers":{"Authorization":"Bearer abc","Accept":"x"}}', '{"keys":["a","b"]}', '{"key":"k1","value":"v1"}',
  '{"ok":true,"n":1.0,"s":"plain"}', '{"a":"x@y.com"}', '{"nested":{"deep":{"secret":"s"}}}', '[1,2,3]', '"just a string"', '{"cookie":"a=b"}', '{"dup":1,"dup":2}', '{"é":"ü","secret":"ü"}',
  '{"url":"https://u:pw12345@h.example/x"}', '{"text":"sk-' + b(30, "z") + '"}', '{"unterminated":"x', '{"a":{"b":}}', '[{"headers":[{"x":"y"}]}]', '{"data":{"keys":{"a":1}}}',
  '{"msg":"token=abc123"}', '{"escaped":"pass\\u0077ord=abc"}', '{"k\\u0065y":"v"}',
];

const fragments = [...SECRETS, ...PLAIN, ...JSONS];
const sep = [" ", "\n", " and ", ", ", "; ", " (", ") ", "\"", "'", "", " = ", ": "];
function compose(r: () => number): string {
  const parts: string[] = [];
  for (let i = 1 + Math.floor(r() * 4); i > 0; i--) parts.push(pick(r, fragments));
  let s = parts.join(pick(r, sep));
  if (r() < 0.25) s = `${pick(r, ["log: ", "error ", "{", "[", "msg=", "prefix ", "\"x\": ", "(", "\t"])}${s}${pick(r, ["", ".", "}", "]", "\n", " end"])}`;
  if (r() < 0.1) s = s.toUpperCase();
  if (r() < 0.05) s = `${s} ${JSONS.map(() => "{\"a\":1}").join(" ")}`;
  return s;
}

const edge: string[] = [
  ...SECRETS, ...PLAIN, ...JSONS,
  "{".repeat(30) + '"a":1' + "}".repeat(30), "[".repeat(40), "{" + '"a":'.repeat(5), "{" + b(20) + "}", '{"a":1} '.repeat(20) + '{"password":"x"}', '{"a":1} '.repeat(20) + '{"b":"token=zzz"}', '[{"a":[{"b":[{"c":"d"}]}]}]'.repeat(3),
  "password=" + "x".repeat(5000), "token=" + "é".repeat(100), "A".repeat(20000), "-----BEGIN PRIVATE KEY-----" + "A".repeat(20000), "-----BEGIN PRIVATE KEY-----\nAAAAAAAAAAAAAAAAAAAAAAAA",
  "Authorization: Bearer \n", "password =\n", "password:", "[redacted]", "password=[redacted]", "key=[redacted]12345678", "?key=12345678&code=abcdefgh1&ticket=1234567890",
  "https://hooks.slack.com/services/[redacted]", "see (https://hooks.slack.com/services/T/B/X) now", "https://user:p@ss@host/", "http://@host", "mailto:a@b.co", "x@" + "a".repeat(300) + ".com",
  "ſecret=abc", "password=Key", "SECRET=ß", "tOkEn: AbC", "API_KEY = 'a b c'", '"password" : "a\\"b"', "'token' : 'x'", "pass word=1", "mypasswordx=1", "a".repeat(64) + "password=1", "a".repeat(70) + "password=1",
  "\u{1F600} password=\u{1F600}", "token=\u{1F600}\u{1F600}", "line1\r\npassword=1\r\nline3", "cookie: a=b\r\nHost: x", 'cookie: "a=b c"; x=y', "Cookie: a=b; c=d; e=f\nnext",
];
const cases: any[] = [];
const seen = new Set<string>();
function add(text: string) {
  if (seen.has(text)) return;
  seen.add(text);
  cases.push({ text, redactText: redactText(text), redactSecrets: redactSecrets(text), containsSecret: containsSecret(text), redactPostText: redactPostText(text) });
}
for (const t of edge) add(t);
for (let seed = 1; cases.length < 1400; seed++) add(compose(rng(seed * 31)));

// ---- values ------------------------------------------------------------------------------------------------------
const valueCases: any[] = [];
const valueSamples: any[] = [
  { password: "abc", user: "bob", nested: { token: "t", ok: 1 } }, { headers: { Authorization: "Bearer abcdefghij", Accept: "x", list: ["a", "b"] } }, { name: "api_key", value: "vvv", other: "o" },
  { key: "k", value: "secret-ish" }, { name: "plain", value: "visible" }, [{ cookie: "a=b" }, "x@y.com", 5, true, null], { "a@b.com": "x" }, { text: "token=abc and sk-" + b(30, "q") },
  { deep: { a: { b: { c: { d: "password=zz" } } } } }, { keys: ["a"], key: "x" }, { Headers: { a: { b: "c" } } }, { n: 1.5, big: 12345678901234, s: "é" },
  { arr: Array.from({ length: 40 }, (_, i) => ({ i })) }, "plain string with sk-" + b(30, "z"), 12, null,
];
let nested: any = "leaf";
for (let i = 0; i < 40; i++) nested = { n: nested };
valueSamples.push(nested);
for (const value of valueSamples) valueCases.push({ value, redactValue: redactValue(value), toSecretSafeValue: toSecretSafeValue(value) });
for (let seed = 1; seed <= 150; seed++) {
  const r = rng(seed * 77);
  const obj: any = {};
  for (let i = Math.floor(r() * 5); i >= 0; i--) obj[pick(r, ["a", "token", "password", "x-api-key", "data", "headers", "name", "key", "value", "msg", "list", "Authorization"])] = r() < 0.5 ? compose(rng(seed * 5 + i)) : r() < 0.5 ? { inner: compose(rng(seed + i)), key: pick(r, ["secret", "k", "api_key"]), value: "v" } : [compose(rng(seed + 3)), 1];
  valueCases.push({ value: obj, redactValue: redactValue(obj), toSecretSafeValue: toSecretSafeValue(obj) });
}

// ---- registered secrets session (global state in TS): ordered ops -------------------------------------------------
const session: any[] = [];
const sessionTexts = [
  "my secret is correct-horse-battery and more", "url https://example.com/correct-horse-battery/x", "https://user:correct-horse-battery@host/x", "key=correct-horse-battery;", "token correct-horse-battery.", "see correct%2Dhorse", "xcorrect-horse-batteryy",
  "pw p@ss w0rd!! here", "pw%20 p%40ss%20w0rd!!", "a short abc", "public-value-123456 and sk-" + b(30, "p"), "https://public-value-123456.example.com/x", "public-value-123456-extra", "public-value-123456.",
  '{"a":"correct-horse-battery"}', '{"correct-horse-battery":1}', "Authorization: correct-horse-battery", "bearer-ish correct-horse-battery-2", "JSON \\\"quote\\\" in \"say \\\"hi\\\" now\" end",
  "say \"hi\" now", "say \\\"hi\\\" now", "日本語パスワード here 日本語パスワード", "emoji \u{1F511}secretkey\u{1F511} x", "https://[::1]/correct-horse-battery",
  "https://correct-horse-battery.example.org/path/correct-horse-battery", "user@correct-horse-battery", "https://a:b@correct-horse-battery/x",
];
const rec = (kind: string, args: any) => session.push({ op: kind, ...args });
const doTexts = (label: string) => {
  for (const text of sessionTexts) session.push({ op: "redact", stage: label, text, redactText: redactText(text), redactSecrets: redactSecrets(text), containsSecret: containsSecret(text), redactPostText: redactPostText(text) });
};
doTexts("none");
registerSecretValues(["correct-horse-battery"]);
rec("registerSecrets", { values: ["correct-horse-battery"], allowShort: false });
doTexts("one");
registerSecretValues(["abc", "short"]);
rec("registerSecrets", { values: ["abc", "short"], allowShort: false });
doTexts("short-ignored");
registerSecretValues(["abc", "p@ss w0rd!!", 'say "hi" now', "日本語パスワード", "\u{1F511}secretkey\u{1F511}"], { allowShort: true });
rec("registerSecrets", { values: ["abc", "p@ss w0rd!!", 'say "hi" now', "日本語パスワード", "\u{1F511}secretkey\u{1F511}"], allowShort: true });
doTexts("many");
registerPublicValues(["public-value-123456", "https://public-value-123456.example.com/x", ""]);
rec("registerPublic", { values: ["public-value-123456", "https://public-value-123456.example.com/x", ""] });
registerSecretValues(["public-value-123456", "correct-horse-battery-2"]);
rec("registerSecrets", { values: ["public-value-123456", "correct-horse-battery-2"], allowShort: false });
doTexts("public");
for (const value of [{ a: "correct-horse-battery", b: ["abc"], correct_horse: 1 }, "x p@ss w0rd!! y"]) session.push({ op: "value", value, redactValue: redactValue(value), toSecretSafeValue: toSecretSafeValue(value) });

writeFileSync(join(out, "redaction.json"), `${JSON.stringify({ cases, valueCases, session })}\n`);
const changed = cases.filter((c) => c.redactText !== c.text).length;
console.log(JSON.stringify({ cases: cases.length, changed, values: valueCases.length, session: session.length, contains: cases.filter((c) => c.containsSecret).length, post: cases.filter((c) => c.redactPostText !== c.text).length }));
