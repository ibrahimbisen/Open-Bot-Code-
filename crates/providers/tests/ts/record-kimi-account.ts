// Records the TypeScript Kimi account readers (kimi-usage.ts, kimi-sign-in-check.ts, kimi-region.ts) with real
// files and a scripted fetch into tests/fixtures/kimi-account.cases.json, for kimi_account.rs. Bun's Response.json()
// keeps a byte order mark that Node's strips, so record-node-fetch.mjs covers the body reads with Node.
// Run with an empty home folder (the default-home case writes there; Bun reads HOME once, at start):
//   HOME="$(mktemp -d)" bun crates/providers/tests/ts/record-kimi-account.ts
import { mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { Effect, Option, Result } from "effect";
import { isPythonKimiCli, kimiPythonSavedRegionEnv } from "../../../../src/backend/kimi-region";
import { kimiSavedSignInCheck, kimiSavedSignInVersion } from "../../../../src/backend/kimi-sign-in-check";
import { readKimiSavedSignIn, readKimiUsage } from "../../../../src/backend/kimi-usage";

type Json = Record<string, unknown>;
type Reply = { status: number; body?: string } | { throws: string };
type Step =
  | { op: "usage"; python: boolean }
  | { op: "signIn"; python: boolean }
  | { op: "version"; python: boolean }
  | { op: "after"; model: string | null }
  | { op: "start" }
  | { op: "region" }
  | { op: "write"; files: Record<string, string> };
interface Case {
  name: string;
  defaultHome?: boolean;
  files?: Record<string, string>;
  env?: Record<string, string>;
  responses?: Record<string, Reply>;
  steps: Step[];
}

const DEFAULT = "https://api.kimi.com/coding/v1";
const LATER = 4_102_444_800;
const token = (fields: Json) => JSON.stringify(fields);
const SHARE = { KIMI_SHARE_DIR: "<home>/share" };
const CODE = { KIMI_CODE_HOME: "<home>/code" };
const managedConfig = (extra = "") =>
  `default_model = "kimi-code/kimi-for-coding"\n\n[providers."managed:kimi-code"]\ntype = "kimi"\n${extra}\n[providers."managed:kimi-code".oauth]\nstorage = "file"\nkey = "oauth/kimi-code"\n`;
const signedIn = (config: string, credential: Json = { access_token: "tok-a", refresh_token: "ref-a", expires_at: LATER }) => ({
  "share/config.toml": config,
  "share/credentials/kimi-code.json": token(credential),
});
const usage = (body: unknown, status = 200): Record<string, Reply> => ({
  [`${DEFAULT}/usages`]: { status, body: typeof body === "string" ? body : JSON.stringify(body) },
});
const usageCase = (name: string, body: unknown, status = 200): Case => ({
  name,
  files: signedIn(managedConfig()),
  env: SHARE,
  responses: usage(body, status),
  steps: [{ op: "usage", python: true }],
});

const cases: Case[] = [
  { name: "usage without config", env: SHARE, steps: [{ op: "usage", python: true }] },
  { name: "usage without credential file", files: { "share/config.toml": managedConfig() }, env: SHARE, steps: [{ op: "usage", python: true }] },
  usageCase("usage weekly detail and rolling limit", {
    usage: { limit: "100", used: "25", remaining: "75", resetTime: "2026-12-17T00:00:00Z" },
    limits: [
      { window: { duration: 300, timeUnit: "TIME_UNIT_MINUTE" }, detail: { limit: "50", remaining: "10", resetTime: "2026-12-10T15:00:00Z" } },
    ],
  }),
  usageCase("usage ratios with monthly binding", {
    usages: {
      limit_5h: { used_ratio: 0.5, reset_time: "2026-12-10T12:00:00+08:00" },
      limit_7d: { used_ratio: "0.2", reset_time: "2026-12-14" },
      limit_month_total: { used_ratio: 0.9, reset_time: "Thu, 31 Dec 2026 16:00:00 GMT" },
    },
  }),
  usageCase("usage weekly binds when higher", {
    usages: { limit_7d: { used_ratio: 0.95 }, limit_month_total: { used_ratio: 0.3, reset_time: "2026-12-31T00:00:00Z" } },
  }),
  usageCase("usage both full monthly resets later", {
    usages: {
      limit_7d: { used_ratio: 1, reset_time: "2026-12-14T00:00:00Z" },
      limit_month_total: { used_ratio: 1.2, reset_time: "2026-12-31T00:00:00Z" },
    },
  }),
  usageCase("usage both full weekly resets later", {
    usages: {
      limit_7d: { used_ratio: 1, reset_time: "2027-01-14T00:00:00Z" },
      limit_month_total: { used_ratio: 1, reset_time: "2026-12-31T00:00:00Z" },
    },
  }),
  usageCase("usage both full without reset times", {
    usages: { limit_7d: { used_ratio: 1 }, limit_month_total: { used_ratio: 1 } },
  }),
  usageCase("usage only monthly", { usages: { limit_month_total: { used_ratio: "0.25" } } }),
  usageCase("usage shortest of many windows", {
    limits: [
      { window: { duration: 1, timeUnit: "TIME_UNIT_DAY" }, detail: { limit: 10, used: 1 } },
      { window: { duration: 5, timeUnit: "TIME_UNIT_HOUR" }, detail: { limit: 10, used: 2 } },
      { window: { duration: 2, timeUnit: "TIME_UNIT_HOUR" }, detail: { limit: 10, used: 3 } },
      { window: { duration: 3, timeUnit: "TIME_UNIT_WEEK" }, detail: { limit: 10, used: 4 } },
      { limit: 10, used: 5 },
    ],
  }),
  usageCase("usage window with unknown unit first", {
    limits: [
      { window: { duration: 3, timeUnit: "TIME_UNIT_WEEK" }, detail: { limit: 10, used: 4 } },
      { window: { duration: 2, timeUnit: "TIME_UNIT_HOUR" }, detail: { limit: 10, used: 3 } },
    ],
  }),
  usageCase("usage window with object property unit", {
    limits: [
      { window: { duration: 3, timeUnit: "constructor" }, detail: { limit: 10, used: 4 } },
      { window: { duration: 2, timeUnit: "TIME_UNIT_HOUR" }, detail: { limit: 10, used: 3 } },
      { window: { duration: 1, timeUnit: "__proto__" }, detail: { limit: 10, used: 6 } },
    ],
  }),
  usageCase("usage window without detail record", {
    limits: [{ window: { duration: 4, timeUnit: "TIME_UNIT_HOUR" }, limit: "8", remaining: "2", resetTime: "bad date" }],
  }),
  usageCase("usage detail counts as text", {
    usage: { limit: " 0x10 ", used: "", resetTime: "" },
    limits: [{ window: { duration: "60", timeUnit: "TIME_UNIT_MINUTE" }, detail: { limit: "1e1", used: "+2.5" } }],
  }),
  usageCase("usage detail counts that are not numbers", {
    usage: { limit: "ten", used: 1 },
    limits: [
      { window: { duration: 1, timeUnit: "TIME_UNIT_HOUR" }, detail: { limit: null, used: 1 } },
      { window: { duration: 2, timeUnit: "TIME_UNIT_HOUR" }, detail: { limit: 10, used: true } },
      { window: { duration: 3, timeUnit: "TIME_UNIT_HOUR" }, detail: { limit: "Infinity", used: 1 } },
      { window: { duration: 4, timeUnit: "TIME_UNIT_HOUR" }, detail: { limit: 10, used: 1, resetTime: 5 } },
    ],
  }),
  usageCase("usage limit zero or below", {
    usage: { limit: 0, used: 1 },
    limits: [{ detail: { limit: -5, used: 1 } }],
    usages: { limit_7d: { used_ratio: 0.1 } },
  }),
  usageCase("usage spent from remaining and clamped", {
    usage: { limit: 10, remaining: 15 },
    limits: [{ detail: { limit: 10, used: 30 } }],
  }),
  usageCase("usage spent missing", { usage: { limit: 10 }, limits: [{ detail: { limit: 10, remaining: "x" } }] }),
  usageCase("usage ratio missing or bad", {
    usages: { limit_5h: { reset_time: "2026-12-10T12:00:00Z" }, limit_7d: { used_ratio: "0.5", reset_time: 7 }, limit_month_total: [] },
  }),
  usageCase("usage records that are arrays", { usage: [], usages: [], limits: [[], 5, "x", null] }),
  usageCase("usage empty object", {}),
  usageCase("usage json null", "null"),
  usageCase("usage json array", "[1,2]"),
  usageCase("usage json text", '"text"'),
  usageCase("usage refused 401", "", 401),
  usageCase("usage refused 403", "", 403),
  usageCase("usage missing 404", "", 404),
  usageCase("usage server error", "oops", 500),
  usageCase("usage teapot", "", 418),
  usageCase("usage created", JSON.stringify({ usages: { limit_7d: { used_ratio: 0.1 } } }), 201),
  {
    name: "usage fetch fails on default address",
    files: signedIn(managedConfig()),
    env: SHARE,
    responses: { [`${DEFAULT}/usages`]: { throws: "fetch failed" } },
    steps: [{ op: "usage", python: true }],
  },
  {
    name: "usage times out",
    files: signedIn(managedConfig()),
    env: SHARE,
    responses: { [`${DEFAULT}/usages`]: { throws: "The operation was aborted due to timeout" } },
    steps: [{ op: "usage", python: true }],
  },
  {
    name: "usage expired token",
    files: signedIn(managedConfig(), { access_token: "tok-a", expires_at: 1 }),
    env: SHARE,
    responses: usage({ usages: { limit_7d: { used_ratio: 0.1 } } }),
    steps: [{ op: "usage", python: true }],
  },
  {
    name: "usage own address falls back after 404",
    files: signedIn(managedConfig('base_url = "https://api.kimi.ai/coding/v1/"')),
    env: SHARE,
    responses: {
      "https://api.kimi.ai/coding/v1/usages": { status: 404, body: "" },
      ...usage({ usages: { limit_7d: { used_ratio: 0.3 } } }),
    },
    steps: [{ op: "usage", python: true }],
  },
  {
    name: "usage own address falls back after failure",
    files: signedIn(managedConfig('base_url = "https://api.kimi.ai/coding/v1"')),
    env: SHARE,
    responses: {
      "https://api.kimi.ai/coding/v1/usages": { status: 500, body: "" },
      ...usage({ usages: { limit_7d: { used_ratio: 0.3 } } }),
    },
    steps: [{ op: "usage", python: true }],
  },
  {
    name: "usage own address falls back after null",
    files: signedIn(managedConfig('base_url = "https://api.kimi.ai/coding/v1"')),
    env: SHARE,
    responses: { "https://api.kimi.ai/coding/v1/usages": { status: 200, body: "null" }, ...usage("", 404) },
    steps: [{ op: "usage", python: true }],
  },
  {
    name: "usage own address answers",
    files: signedIn(managedConfig('base_url = "https://api.kimi.ai/coding/v1"')),
    env: SHARE,
    responses: { "https://api.kimi.ai/coding/v1/usages": { status: 200, body: JSON.stringify({ usages: { limit_5h: { used_ratio: 0.7 } } }) } },
    steps: [{ op: "usage", python: true }],
  },
  {
    name: "usage fallback fails",
    files: signedIn(managedConfig('base_url = "https://api.kimi.ai/coding/v1"')),
    env: SHARE,
    responses: {
      "https://api.kimi.ai/coding/v1/usages": { throws: "fetch failed" },
      [`${DEFAULT}/usages`]: { status: 502, body: "" },
    },
    steps: [{ op: "usage", python: true }],
  },
  {
    name: "usage address from environment",
    files: signedIn(managedConfig('base_url = "https://api.kimi.ai/coding/v1"')),
    env: { ...SHARE, KIMI_CODE_BASE_URL: "  https://proxy.example.com:8443/kimi//  " },
    responses: { "https://proxy.example.com:8443/kimi/usages": { status: 200, body: JSON.stringify({ usages: { limit_7d: { used_ratio: 0.6 } } }) } },
    steps: [{ op: "usage", python: true }],
  },
  {
    name: "usage kimi code home",
    files: {
      "code/config.toml": managedConfig(),
      "code/credentials/kimi-code.json": token({ access_token: "tok-code", expires_at: LATER }),
    },
    env: CODE,
    responses: usage({ usages: { limit_7d: { used_ratio: 0.15 } } }),
    steps: [{ op: "usage", python: false }],
  },
  {
    name: "usage default homes",
    defaultHome: true,
    files: {
      ".kimi/config.toml": managedConfig(),
      ".kimi/credentials/kimi-code.json": token({ access_token: "tok-py" }),
      ".kimi-code/config.toml": "",
      ".kimi-code/credentials/kimi-code.json": token({ access_token: "tok-code" }),
    },
    responses: usage({ usages: { limit_7d: { used_ratio: 0.15 } } }),
    steps: [
      { op: "usage", python: true },
      { op: "usage", python: false },
      { op: "signIn", python: true },
      { op: "signIn", python: false },
    ],
  },
  ...signInCases(),
  ...checkCases(),
  ...regionCases(),
];

function signInCases(): Case[] {
  const read = (name: string, config: string, credentials: Record<string, string>, env: Record<string, string> = SHARE): Case => ({
    name,
    files: {
      "share/config.toml": config,
      ...Object.fromEntries(Object.entries(credentials).map(([key, value]) => [`share/credentials/${key}`, value])),
    },
    env,
    steps: [
      { op: "signIn", python: true },
      { op: "version", python: true },
    ],
  });
  const ok = token({ access_token: "tok-a", refresh_token: "ref-a", expires_at: LATER });
  return [
    read("sign-in managed", managedConfig(), { "kimi-code.json": ok }),
    read("sign-in unmanaged default name", 'default_model = "x"\n', { "kimi-code.json": ok }),
    read("sign-in single quoted headers", "[providers.'managed:kimi-code'] # managed\nbase_url = 'https://api.kimi.ai/coding/v1'\n[ providers.'managed:kimi-code'.oauth ]\nkey = 'oauth/other'\n", {
      "other.json": ok,
    }),
    read("sign-in inline oauth key", '[providers."managed:kimi-code"]\noauth = { storage = "file", key = "oauth/inline" }\n', { "inline.json": ok }),
    read("sign-in key without prefix", '[providers."managed:kimi-code".oauth]\nkey = "plain"\n', { "plain.json": ok }),
    read("sign-in key with slash", '[providers."managed:kimi-code".oauth]\nkey = "oauth/a/b"\n', { "kimi-code.json": ok }),
    read("sign-in key with backslash", '[providers."managed:kimi-code".oauth]\nkey = "oauth/a\\\\b"\n', { "kimi-code.json": ok }),
    read("sign-in key hidden", '[providers."managed:kimi-code".oauth]\nkey = "oauth/.secret"\n', { ".secret.json": ok }),
    read("sign-in key empty", '[providers."managed:kimi-code".oauth]\nkey = ""\n', { "kimi-code.json": ok }),
    read("sign-in key only oauth prefix", '[providers."managed:kimi-code".oauth]\nkey = "oauth/"\n', { "kimi-code.json": ok }),
    read("sign-in first values win", '[providers."managed:kimi-code"]\nbase_url = "https://one.example.com/v1"\nbase_url = "https://two.example.com/v1"\n[providers."managed:kimi-code".oauth]\nkey = "oauth/first"\nkey = "oauth/second"\n', {
      "first.json": ok,
    }),
    read("sign-in values outside the sections", 'base_url = "https://top.example.com/v1"\n[other]\nkey = "oauth/other"\n[providers."managed:kimi-code".oauthx]\nkey = "oauth/x"\n', { "kimi-code.json": ok }),
    read("sign-in crlf and byte order mark", '\uFEFF[providers."managed:kimi-code"]\r\nbase_url = "https://crlf.example.com/v2/"\r\n[providers."managed:kimi-code".oauth]\r\nkey = "oauth/crlf"\r\n', { "crlf.json": ok }),
    read("sign-in header with trailing text", '[providers."managed:kimi-code"] extra\nbase_url = "https://x.example.com/v1"\n', { "kimi-code.json": ok }),
    read("sign-in empty base url", '[providers."managed:kimi-code"]\nbase_url = ""\n', { "kimi-code.json": ok }),
    read("sign-in http address", '[providers."managed:kimi-code"]\nbase_url = "http://api.kimi.com/coding/v1"\n', { "kimi-code.json": ok }),
    read("sign-in address with user", '[providers."managed:kimi-code"]\nbase_url = "https://me:pw@api.kimi.com/coding/v1"\n', { "kimi-code.json": ok }),
    read("sign-in address with query", '[providers."managed:kimi-code"]\nbase_url = "https://api.kimi.com/coding/v1?x=1"\n', { "kimi-code.json": ok }),
    read("sign-in address with empty query and hash", '[providers."managed:kimi-code"]\nbase_url = "https://API.Kimi.com:443/coding/v1/?#"\n', { "kimi-code.json": ok }),
    read("sign-in address with fragment", '[providers."managed:kimi-code"]\nbase_url = "https://api.kimi.com/coding/v1#top"\n', { "kimi-code.json": ok }),
    read("sign-in address not a url", '[providers."managed:kimi-code"]\nbase_url = "api.kimi.com"\n', { "kimi-code.json": ok }),
    read("sign-in address with path dots", '[providers."managed:kimi-code"]\nbase_url = "https://api.kimi.com/a/../coding/./v1///"\n', { "kimi-code.json": ok }),
    read("sign-in token without refresh", managedConfig(), { "kimi-code.json": token({ access_token: "tok-a" }) }),
    read("sign-in token with null refresh", managedConfig(), { "kimi-code.json": token({ access_token: "tok-a", refresh_token: null }) }),
    read("sign-in token with empty refresh", managedConfig(), { "kimi-code.json": token({ access_token: "tok-a", refresh_token: "" }) }),
    read("sign-in token with number refresh", managedConfig(), { "kimi-code.json": token({ access_token: "tok-a", refresh_token: 5 }) }),
    read("sign-in token empty access", managedConfig(), { "kimi-code.json": token({ access_token: "" }) }),
    read("sign-in token expiry text", managedConfig(), { "kimi-code.json": token({ access_token: "tok-a", expires_at: "1" }) }),
    read("sign-in token expiry null", managedConfig(), { "kimi-code.json": token({ access_token: "tok-a", expires_at: null }) }),
    read("sign-in token expiry fraction", managedConfig(), { "kimi-code.json": token({ access_token: "tok-a", expires_at: 1.5 }) }),
    read("sign-in token extra fields", managedConfig(), { "kimi-code.json": token({ access_token: "tok-a", scope: "x", token_type: "Bearer" }) }),
    read("sign-in token not json", managedConfig(), { "kimi-code.json": "{access_token: tok}" }),
    read("sign-in token array", managedConfig(), { "kimi-code.json": "[]" }),
    read("sign-in token with byte order mark", managedConfig(), { "kimi-code.json": `\uFEFF${token({ access_token: "tok-a" })}` }),
    read("sign-in environment trims share dir", managedConfig(), { "kimi-code.json": ok }, { KIMI_SHARE_DIR: "  <home>/share  " }),
  ];
}

function checkCases(): Case[] {
  const models = (status: number): Record<string, Reply> => ({ [`${DEFAULT}/models`]: { status, body: '{"data":[]}' } });
  const refused = signedIn(managedConfig());
  return [
    { name: "check model not managed", files: refused, env: SHARE, responses: models(401), steps: [{ op: "after", model: "kimi-k2" }, { op: "start" }] },
    { name: "check no model", files: refused, env: SHARE, responses: models(401), steps: [{ op: "after", model: null }] },
    { name: "check no sign-in", env: SHARE, responses: models(401), steps: [{ op: "after", model: "kimi-code/kimi-for-coding" }, { op: "start" }] },
    {
      name: "check unmanaged sign-in",
      files: { "share/config.toml": "", "share/credentials/kimi-code.json": token({ access_token: "tok-a" }) },
      env: SHARE,
      responses: models(401),
      steps: [{ op: "after", model: "kimi-code/kimi-for-coding" }, { op: "start" }],
    },
    { name: "check server accepts", files: refused, env: SHARE, responses: models(200), steps: [{ op: "after", model: "kimi-code/kimi-for-coding" }, { op: "start" }] },
    { name: "check server forbids", files: refused, env: SHARE, responses: models(403), steps: [{ op: "after", model: "kimi-code/kimi-for-coding" }] },
    {
      name: "check fetch fails",
      files: refused,
      env: SHARE,
      responses: { [`${DEFAULT}/models`]: { throws: "fetch failed" } },
      steps: [{ op: "after", model: "kimi-code/kimi-for-coding" }, { op: "start" }],
    },
    {
      name: "check expired token refused for the turn",
      files: signedIn(managedConfig(), { access_token: "tok-a", refresh_token: "ref-a", expires_at: 1 }),
      env: SHARE,
      responses: models(401),
      steps: [{ op: "after", model: "kimi-code/kimi-for-coding" }, { op: "start" }],
    },
    {
      name: "check lasting refusal until a new sign-in",
      files: refused,
      env: SHARE,
      responses: models(401),
      steps: [
        { op: "start" },
        { op: "after", model: "kimi-code/kimi-for-coding" },
        { op: "start" },
        { op: "start" },
        { op: "write", files: { "share/credentials/kimi-code.json": token({ access_token: "tok-b", refresh_token: "ref-a", expires_at: LATER }) } },
        { op: "start" },
        { op: "write", files: { "share/credentials/kimi-code.json": token({ access_token: "tok-b", refresh_token: "ref-b", expires_at: LATER }) } },
        { op: "start" },
        { op: "write", files: { "share/credentials/kimi-code.json": token({ access_token: "tok-a", refresh_token: "ref-a", expires_at: LATER }) } },
        { op: "start" },
      ],
    },
    {
      name: "check refusal hashes the access token without refresh",
      files: signedIn(managedConfig(), { access_token: "tok-only", expires_at: LATER }),
      env: SHARE,
      responses: { "https://api.kimi.ai/coding/v1/models": { status: 401, body: "" } },
      steps: [
        { op: "write", files: { "share/config.toml": managedConfig('base_url = "https://api.kimi.ai/coding/v1"') } },
        { op: "after", model: "kimi-code/k2" },
        { op: "start" },
        { op: "version", python: true },
      ],
    },
  ];
}

function regionCases(): Case[] {
  const region = (name: string, config: string | null): Case => ({
    name,
    ...(config === null ? {} : { files: { "share/config.toml": config } }),
    env: SHARE,
    steps: [{ op: "region" }],
  });
  return [
    region("region without config", null),
    region("region global", 'base_url = "https://api.kimi.ai/coding/v1"\n'),
    region("region global single quoted with spaces", "[x]\n \t base_url='https://api.kimi.ai/'\n"),
    region("region mainland", 'base_url = "https://api.kimi.com/coding/v1"\n'),
    region("region needs line start", 'xbase_url = "https://api.kimi.ai/coding/v1"\n'),
    region("region after carriage return", 'a = 1\rbase_url = "https://api.kimi.ai/v1"'),
    region("region after line separator", 'a = 1\u2028base_url = "https://api.kimi.ai/v1"'),
    region("region needs the slash", 'base_url = "https://api.kimi.ai"\n'),
    region("region blank lines before", '\n\n   base_url = "https://api.kimi.ai/x"'),
  ];
}

const python = ["0.9.1", "1.2.3", "2.0.0", "10.1", "", "v1", "-1", " 1", "1e5", "+1", "abc", "1.9", "2", "01", "0x10", "\u00a01"];

type Call = { url: string; authorization: string | null; accept: string | null; redirect: string | null };
if (!homedir().startsWith(tmpdir()) || readdirSync(homedir()).some((name) => name.startsWith(".kimi")))
  throw new Error("Run with HOME set to a new empty temp folder: the default-home case writes .kimi files there.");
const root = mkdtempSync(join(tmpdir(), "kimi-account-"));
const out: Json[] = [];
const originalFetch = globalThis.fetch;
const json = (value: unknown) => JSON.parse(JSON.stringify(value)) as unknown;
const errorText = (cause: unknown) => (cause instanceof Error ? cause.message : String(cause));

try {
  for (const [index, spec] of cases.entries()) {
    const home = spec.defaultHome ? homedir() : join(root, `case-${index}`);
    mkdirSync(home, { recursive: true });
    const place = (text: string) => text.split("<home>").join(home);
    const unplace = (value: unknown) => JSON.parse(JSON.stringify(value).split(home).join("<home>")) as unknown;
    const writeFiles = (files: Record<string, string>) => {
      for (const [path, content] of Object.entries(files)) {
        const target = join(home, path);
        mkdirSync(dirname(target), { recursive: true });
        writeFileSync(target, content);
      }
    };
    writeFiles(spec.files ?? {});
    const env: NodeJS.ProcessEnv = Object.fromEntries(Object.entries(spec.env ?? {}).map(([key, value]) => [key, place(value)]));
    let calls: Call[] = [];
    globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
      const url = String(input);
      const headers = new Headers(init?.headers);
      calls.push({ url, authorization: headers.get("authorization"), accept: headers.get("accept"), redirect: init?.redirect ?? null });
      const reply = spec.responses?.[url];
      if (!reply) throw new TypeError("fetch failed");
      if ("throws" in reply) {
        if (reply.throws.includes("timeout")) throw new DOMException(reply.throws, "TimeoutError");
        throw new TypeError(reply.throws);
      }
      return new Response(reply.body ?? "", { status: reply.status });
    }) as typeof fetch;
    const check = kimiSavedSignInCheck(() => env);
    const steps: Json[] = [];
    for (const step of spec.steps) {
      calls = [];
      let result: unknown;
      switch (step.op) {
        case "usage": {
          const read = await Effect.runPromise(Effect.result(readKimiUsage(step.python, env)));
          result = Result.isSuccess(read) ? { ok: json(read.success) } : { error: errorText(read.failure.cause) };
          break;
        }
        case "signIn": {
          const signIn = await Effect.runPromise(readKimiSavedSignIn(step.python, env));
          result = Option.isSome(signIn) ? json(signIn.value) : null;
          break;
        }
        case "version":
          result = await Effect.runPromise(kimiSavedSignInVersion(step.python, env));
          break;
        case "after":
          result = await Effect.runPromise(check.refusedAfterEmptyAnswer(step.model));
          break;
        case "start":
          result = await Effect.runPromise(check.refusedAtStart());
          break;
        case "region":
          result = kimiPythonSavedRegionEnv(env, home);
          break;
        case "write":
          writeFiles(step.files);
          result = null;
          break;
      }
      steps.push({ ...step, result: unplace(result), calls });
    }
    out.push({
      name: spec.name,
      defaultHome: spec.defaultHome === true,
      files: spec.files ?? {},
      env: spec.env ?? {},
      responses: spec.responses ?? {},
      steps,
    });
  }
} finally {
  globalThis.fetch = originalFetch;
  rmSync(root, { recursive: true, force: true });
  rmSync(homedir(), { recursive: true, force: true });
}

const fixture = {
  cases: out,
  python: python.map((version) => ({ version, python: isPythonKimiCli({ version }) })),
};
writeFileSync(resolve(import.meta.dirname, "../fixtures/kimi-account.cases.json"), `${JSON.stringify(fixture, null, 1)}\n`);
console.log("wrote", out.length, "cases");
