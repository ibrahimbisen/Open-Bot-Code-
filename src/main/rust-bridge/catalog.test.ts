// biome-ignore-all lint/plugin: fixture replay is deliberately untyped JSON in and out; the compared outcome is the check.
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test feeds JSON fixture params to typed functions; the compared outcome is the check.
// Conformance for the catalog crate (crates/catalog). Fixtures: tests/conformance/fixtures/catalog-*.json.
//   - "recorded" fixtures hold what the TypeScript code returns. This test re-runs the TS code and checks them,
//     and `cargo test -p codebot-catalog --test conformance` replays the same files through the Rust code.
//   - "sample" fixtures cover Rust-only or private TS functions; their values come from reading the TS source.
// Regenerate recorded fixtures: CATALOG_WRITE_FIXTURES=1 bunx vitest run src/main/rust-bridge/catalog.test.ts
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { agentTemplateSnapshotProblem } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { zipSync } from "fflate";
import { describe, expect, it } from "vitest";
import { homeSkillTagSlug } from "../../backend/home-skills";
import { memoryPromptLine, memorySitesForHost, normalizeMemorySite } from "../../backend/memory-store";
import { websiteMatchesOrigin } from "../../backend/password-vault";
import { readSkillFrontmatter } from "../../backend/skill-frontmatter";
// biome-ignore lint/style/noRestrictedImports: the fixtures pin the renderer helper that builds the plugin MCP config.
import { createPluginAppConfig } from "../../renderer/src/features/settings/marketplace-plugin-catalog";
import { imageMimeType } from "../agent-marketplace-service";
import { catalogPluginSlug, loadCatalogPluginServers } from "../analytics-plugin-catalog";
import { allowedSignInPage } from "../password-managers/password-managers-service";
import { inspectArchive, inspectSkillMarkdown, isUnsafeArchivePath } from "../skill-package";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const fixtureDir = join(root, "tests", "conformance", "fixtures");
const FAILED = -32000;

interface CatalogFixture {
  format: 1;
  name: string;
  source: "recorded" | "sample";
  method: string;
  params: unknown;
  events: [];
  outcome: { result: unknown } | { error: { code: number; message: string } };
}

const text = new TextEncoder();
const b64 = (bytes: Uint8Array) => Buffer.from(bytes).toString("base64");
const skillMarkdown = (name: string, description: string) =>
  `---\nname: ${name}\ndescription: ${description}\n---\n\n# Body\n`;
const zip = (files: Record<string, string>) =>
  b64(zipSync(Object.fromEntries(Object.entries(files).map(([k, v]) => [k, text.encode(v)]))));
const tooManyFiles = zip(Object.fromEntries(Array.from({ length: 201 }, (_, i) => [`f${i}.txt`, "x"])));

type P = Record<string, unknown>;

async function runTs(method: string, params: unknown): Promise<unknown> {
  const p = params as P;
  switch (method) {
    case "catalog:skills.frontmatter":
      return readSkillFrontmatter(p.text as string, p.slug as string);
    case "catalog:skills.inspectMarkdown":
      return inspectSkillMarkdown(p.markdown as string);
    case "catalog:skills.inspectArchive":
      return inspectArchive(new Uint8Array(Buffer.from(p.base64 as string, "base64")));
    case "catalog:skills.slugify":
      return inspectSkillMarkdown(`---\nname: ${JSON.stringify(p.name)}\ndescription: d\n---\n`).slug;
    case "catalog:skills.unsafePath":
      return isUnsafeArchivePath(p.name as string);
    case "catalog:skills.homeTagSlug":
      return homeSkillTagSlug(p.id as string);
    case "catalog:plugins.appConfig":
      return createPluginAppConfig(p.app as never);
    case "catalog:plugins.slugFor":
      return catalogPluginSlug(p.config as never, p.servers as never, p.home as string);
    case "catalog:plugins.servers":
      return Effect.runPromise(loadCatalogPluginServers(resolve(root, p.root as string)));
    case "catalog:agents.snapshotProblem":
      return agentTemplateSnapshotProblem(p.snapshot as never);
    case "catalog:agents.imageMime":
      return imageMimeType(new Uint8Array(Buffer.from(p.base64 as string, "base64")));
    case "catalog:memory.normalizeSite":
      return normalizeMemorySite(p.value as string);
    case "catalog:memory.sitesForHost":
      return memorySitesForHost(p.value as string);
    case "catalog:memory.promptLine":
      return memoryPromptLine(p.text as string, p.block as string);
    case "catalog:password.websiteMatches":
      return websiteMatchesOrigin(p.website as never, p.origin as string);
    case "catalog:password.signInPage":
      return allowedSignInPage(p.url as string | null, p.hosts as string[]);
    default:
      throw new Error(`No TypeScript runner for ${method}.`);
  }
}

async function outcomeOf(method: string, params: unknown): Promise<CatalogFixture["outcome"]> {
  try {
    const value = await runTs(method, params);
    return { result: value === undefined ? null : JSON.parse(JSON.stringify(value)) };
  } catch (error) {
    return { error: { code: FAILED, message: error instanceof Error ? error.message : String(error) } };
  }
}

const mdFront = (t: string, slug = "my-skill") => ({ method: "catalog:skills.frontmatter", params: { text: t, slug } });
const longText = "x".repeat(1025);
const server = (over: P = {}) => ({
  slug: "figma",
  name: "Figma",
  transport: "stdio",
  url: "",
  command: "~/bin/figma",
  args: ["--a"],
  setupSteps: [],
  ...over,
});
const snapshot = (over: P = {}) => ({
  name: "Helper",
  title: "Assistant",
  description: "Does things.",
  avatarSeed: "seed-1",
  avatarHue: 30,
  skills: [],
  routines: [],
  ...over,
});
const web = (url: string, autofill: string) => ({ website: { url, autofill } });

const recorded: Array<{ name: string; method: string; params: unknown }> = [
  { name: "skill-frontmatter-ok", ...mdFront(skillMarkdown("my-skill", "Does a thing.")) },
  { name: "skill-frontmatter-bom-crlf", ...mdFront("﻿---\r\nname: my-skill\r\ndescription:  spaced  \r\n---\r\nBody") },
  { name: "skill-frontmatter-missing", ...mdFront("# no frontmatter") },
  { name: "skill-frontmatter-unclosed", ...mdFront("---\nname: my-skill\ndescription: d\n") },
  { name: "skill-frontmatter-invalid-yaml", ...mdFront("---\nname: [unclosed\n---\n") },
  { name: "skill-frontmatter-not-a-map", ...mdFront("---\n- a\n- b\n---\n") },
  { name: "skill-frontmatter-empty-description", ...mdFront("---\nname: my-skill\ndescription: '  '\n---\n") },
  { name: "skill-frontmatter-description-too-long", ...mdFront(skillMarkdown("my-skill", longText)) },
  { name: "skill-frontmatter-name-mismatch", ...mdFront(skillMarkdown("other", "Does a thing.")) },
  { name: "skill-frontmatter-name-number", ...mdFront("---\nname: 12\ndescription: d\n---\n", "12") },
  {
    name: "skill-inspect-markdown-ok",
    method: "catalog:skills.inspectMarkdown",
    params: { markdown: skillMarkdown("Weekly Report!", "Writes it.") },
  },
  {
    name: "skill-inspect-markdown-no-frontmatter",
    method: "catalog:skills.inspectMarkdown",
    params: { markdown: "plain" },
  },
  {
    name: "skill-inspect-markdown-no-name",
    method: "catalog:skills.inspectMarkdown",
    params: { markdown: "---\ndescription: d\n---\n" },
  },
  {
    name: "skill-inspect-markdown-long-name",
    method: "catalog:skills.inspectMarkdown",
    params: { markdown: skillMarkdown("n".repeat(81), "d") },
  },
  {
    name: "skill-inspect-archive-flat",
    method: "catalog:skills.inspectArchive",
    params: { base64: zip({ "SKILL.md": skillMarkdown("pack", "A pack."), "notes/a.txt": "a", "b.txt": "b" }) },
  },
  {
    name: "skill-inspect-archive-wrapper",
    method: "catalog:skills.inspectArchive",
    params: { base64: zip({ "pack/SKILL.md": skillMarkdown("Pack Two", "A pack."), "pack/x.py": "print(1)" }) },
  },
  {
    name: "skill-inspect-archive-no-skill-file",
    method: "catalog:skills.inspectArchive",
    params: { base64: zip({ "README.md": "hi" }) },
  },
  {
    name: "skill-inspect-archive-unsafe-env",
    method: "catalog:skills.inspectArchive",
    params: { base64: zip({ "SKILL.md": skillMarkdown("p", "d"), ".env": "K=1" }) },
  },
  {
    name: "skill-inspect-archive-unsafe-traversal",
    method: "catalog:skills.inspectArchive",
    params: { base64: zip({ "SKILL.md": skillMarkdown("p", "d"), "a/../b.txt": "x" }) },
  },
  {
    name: "skill-inspect-archive-not-zip",
    method: "catalog:skills.inspectArchive",
    params: { base64: b64(text.encode("not a zip")) },
  },
  {
    name: "skill-inspect-archive-too-many-files",
    method: "catalog:skills.inspectArchive",
    params: { base64: tooManyFiles },
  },
  { name: "skill-slugify-plain", method: "catalog:skills.slugify", params: { name: "Weekly Report" } },
  { name: "skill-slugify-accents", method: "catalog:skills.slugify", params: { name: "Crème Brûlée Ünïcode" } },
  { name: "skill-slugify-hash", method: "catalog:skills.slugify", params: { name: "日本語のスキル" } },
  { name: "skill-slugify-long", method: "catalog:skills.slugify", params: { name: "a".repeat(70) } },
  ...[
    "SKILL.md",
    "../x",
    "a//b",
    "/abs",
    ".git/config",
    "node_modules/x/y.js",
    "dir/.env.local",
    "my_private_key.pem",
    "assets/data.zip",
    "assets/Image.PNG",
    "a/./b",
    "scripts/run.sh",
  ].map((name) => ({
    name: `skill-unsafe-path-${name.replace(/[^a-z0-9]+/giu, "_")}`,
    method: "catalog:skills.unsafePath",
    params: { name },
  })),
  { name: "skill-home-tag-slug-ok", method: "catalog:skills.homeTagSlug", params: { id: "home:my-skill" } },
  { name: "skill-home-tag-slug-dots", method: "catalog:skills.homeTagSlug", params: { id: "home:.." } },
  { name: "skill-home-tag-slug-slash", method: "catalog:skills.homeTagSlug", params: { id: "home:a/b" } },
  { name: "skill-home-tag-slug-prefix", method: "catalog:skills.homeTagSlug", params: { id: "workspace:a" } },
  {
    name: "plugin-app-config-stdio",
    method: "catalog:plugins.appConfig",
    params: {
      app: {
        id: "a",
        name: "A",
        server: { name: "airtable", transport: "stdio", command: "npx", args: ["-y", "x"], env: { KEY: "v" } },
      },
    },
  },
  {
    name: "plugin-app-config-http",
    method: "catalog:plugins.appConfig",
    params: {
      app: { id: "a", name: "A", server: { name: "aave", transport: "http", url: "https://mcp.aave.com/mcp" } },
    },
  },
  {
    name: "plugin-servers-sample-catalog",
    method: "catalog:plugins.servers",
    params: { root: "tests/conformance/catalog-data/plugin-catalog" },
  },
  {
    name: "plugin-servers-missing-root",
    method: "catalog:plugins.servers",
    params: { root: "tests/conformance/catalog-data/nope" },
  },
  {
    name: "plugin-slug-http-same-host",
    method: "catalog:plugins.slugFor",
    params: {
      config: { name: "Aave", transport: "http", url: "https://mcp.aave.com/mcp" },
      servers: [server({ slug: "aave", name: "Aave", transport: "http", url: "https://mcp.aave.com/mcp" })],
      home: "/home/u",
    },
  },
  {
    name: "plugin-slug-http-subdomain",
    method: "catalog:plugins.slugFor",
    params: {
      config: { name: "Aave", transport: "http", url: "https://eu.mcp.aave.com/other" },
      servers: [server({ slug: "aave", name: "Aave", transport: "http", url: "https://mcp.aave.com/mcp" })],
      home: "/home/u",
    },
  },
  {
    name: "plugin-slug-http-lookalike",
    method: "catalog:plugins.slugFor",
    params: {
      config: { name: "Aave", transport: "http", url: "https://evilmcp.aave.com.attacker.io/mcp" },
      servers: [server({ slug: "aave", name: "Aave", transport: "http", url: "https://mcp.aave.com/mcp" })],
      home: "/home/u",
    },
  },
  {
    name: "plugin-slug-stdio-home",
    method: "catalog:plugins.slugFor",
    params: {
      config: { name: "Figma", transport: "stdio", command: "/home/u/bin/figma", args: ["--a"] },
      servers: [server()],
      home: "/home/u",
    },
  },
  {
    name: "plugin-slug-stdio-args-differ",
    method: "catalog:plugins.slugFor",
    params: {
      config: { name: "Figma", transport: "stdio", command: "~/bin/figma", args: ["--b"] },
      servers: [server()],
      home: "/home/u",
    },
  },
  { name: "agent-snapshot-ok", method: "catalog:agents.snapshotProblem", params: { snapshot: snapshot() } },
  {
    name: "agent-snapshot-no-name",
    method: "catalog:agents.snapshotProblem",
    params: { snapshot: snapshot({ name: "  " }) },
  },
  {
    name: "agent-snapshot-long-title",
    method: "catalog:agents.snapshotProblem",
    params: { snapshot: snapshot({ title: "t".repeat(121) }) },
  },
  {
    name: "agent-snapshot-no-instructions",
    method: "catalog:agents.snapshotProblem",
    params: { snapshot: snapshot({ description: " " }) },
  },
  {
    name: "agent-snapshot-long-instructions",
    method: "catalog:agents.snapshotProblem",
    params: { snapshot: snapshot({ description: "d".repeat(2001) }) },
  },
  {
    name: "agent-snapshot-bad-seed",
    method: "catalog:agents.snapshotProblem",
    params: { snapshot: snapshot({ avatarSeed: "Bad Seed" }) },
  },
  {
    name: "agent-snapshot-bad-hue",
    method: "catalog:agents.snapshotProblem",
    params: { snapshot: snapshot({ avatarHue: 31 }) },
  },
  {
    name: "agent-snapshot-null-hue",
    method: "catalog:agents.snapshotProblem",
    params: { snapshot: snapshot({ avatarHue: null }) },
  },
  {
    name: "agent-snapshot-too-many-local-skills",
    method: "catalog:agents.snapshotProblem",
    params: {
      snapshot: snapshot({
        skills: Array.from({ length: 11 }, (_, i) => ({
          kind: "embedded",
          slug: `s${i}`,
          name: `S${i}`,
          markdown: "m",
        })),
      }),
    },
  },
  {
    name: "agent-snapshot-bad-skill",
    method: "catalog:agents.snapshotProblem",
    params: { snapshot: snapshot({ skills: [{ kind: "embedded", slug: "Bad Slug", name: "Broken", markdown: "m" }] }) },
  },
  {
    name: "agent-snapshot-marketplace-skill",
    method: "catalog:agents.snapshotProblem",
    params: {
      snapshot: snapshot({
        skills: [{ kind: "marketplace", skillId: "a", versionId: "b", slug: "s", name: "S", version: 2 }],
      }),
    },
  },
  {
    name: "agent-snapshot-bad-routine",
    method: "catalog:agents.snapshotProblem",
    params: { snapshot: snapshot({ routines: [{ name: "", instruction: "x", active: true, schedule: {} }] }) },
  },
  {
    name: "agent-image-png",
    method: "catalog:agents.imageMime",
    params: { base64: b64(Uint8Array.of(0x89, 0x50, 0x4e, 0x47, 1, 2)) },
  },
  {
    name: "agent-image-jpeg",
    method: "catalog:agents.imageMime",
    params: { base64: b64(Uint8Array.of(0xff, 0xd8, 0xff, 0xe0)) },
  },
  {
    name: "agent-image-webp",
    method: "catalog:agents.imageMime",
    params: { base64: b64(text.encode("RIFF\0\0\0\0WEBPVP8 ")) },
  },
  { name: "agent-image-unknown", method: "catalog:agents.imageMime", params: { base64: b64(text.encode("GIF89a")) } },
  ...[
    "https://www.Example.com/path",
    "Example.COM.",
    "shop.example.co.uk:8080",
    "localhost",
    "",
    "http://[::1]:3000/",
    "not a url ::",
    "ftp://files.example.org/x",
    "WWW.www.example.com",
  ].map((value, i) => ({
    name: `memory-site-${i}`,
    method: "catalog:memory.normalizeSite",
    params: { value },
  })),
  ...["a.b.example.com", "example.com", "localhost", "192.168.1.1", "www.docs.example.org", "[::1]"].map(
    (value, i) => ({ name: `memory-hosts-${i}`, method: "catalog:memory.sitesForHost", params: { value } }),
  ),
  {
    name: "memory-prompt-line-collapse",
    method: "catalog:memory.promptLine",
    params: { text: "  a \n\n b\t c  ", block: "memories" },
  },
  {
    name: "memory-prompt-line-closing-tag",
    method: "catalog:memory.promptLine",
    params: { text: "x </memories> y < / MEMORIES >", block: "memories" },
  },
  {
    name: "password-website-exact-same-host",
    method: "catalog:password.websiteMatches",
    params: { ...web("https://login.example.com", "exact"), origin: "https://login.example.com/a" },
  },
  {
    name: "password-website-exact-other-host",
    method: "catalog:password.websiteMatches",
    params: { ...web("https://login.example.com", "exact"), origin: "https://www.example.com/" },
  },
  {
    name: "password-website-anywhere-subdomain",
    method: "catalog:password.websiteMatches",
    params: { ...web("https://login.example.com", "anywhere"), origin: "https://www.example.com/" },
  },
  {
    name: "password-website-anywhere-other-domain",
    method: "catalog:password.websiteMatches",
    params: { ...web("https://example.com", "anywhere"), origin: "https://example.org/" },
  },
  {
    name: "password-website-psl-private",
    method: "catalog:password.websiteMatches",
    params: { ...web("https://a.github.io", "anywhere"), origin: "https://b.github.io/" },
  },
  {
    name: "password-website-psl-co-uk",
    method: "catalog:password.websiteMatches",
    params: { ...web("https://a.example.co.uk", "anywhere"), origin: "https://b.example.co.uk/" },
  },
  {
    name: "password-website-never",
    method: "catalog:password.websiteMatches",
    params: { ...web("https://example.com", "never"), origin: "https://example.com/" },
  },
  {
    name: "password-website-http-page",
    method: "catalog:password.websiteMatches",
    params: { ...web("http://example.com:8080", "anywhere"), origin: "http://example.com:8080/x" },
  },
  {
    name: "password-website-http-page-port",
    method: "catalog:password.websiteMatches",
    params: { ...web("http://example.com", "anywhere"), origin: "http://example.com:8080/x" },
  },
  {
    name: "password-website-saved-http-https-page",
    method: "catalog:password.websiteMatches",
    params: { ...web("http://example.com", "exact"), origin: "https://example.com/" },
  },
  {
    name: "password-website-bare-host",
    method: "catalog:password.websiteMatches",
    params: { ...web("example.com", "anywhere"), origin: "https://sub.example.com" },
  },
  {
    name: "password-website-ip",
    method: "catalog:password.websiteMatches",
    params: { ...web("https://10.0.0.1", "anywhere"), origin: "https://10.0.0.1/" },
  },
  {
    name: "password-website-ftp-saved",
    method: "catalog:password.websiteMatches",
    params: { ...web("ftp://example.com", "anywhere"), origin: "https://example.com/" },
  },
  {
    name: "password-sign-in-ok",
    method: "catalog:password.signInPage",
    params: { url: "https://account.proton.me/start?x=1", hosts: ["account.proton.me"] },
  },
  {
    name: "password-sign-in-http",
    method: "catalog:password.signInPage",
    params: { url: "http://account.proton.me/", hosts: ["account.proton.me"] },
  },
  {
    name: "password-sign-in-port",
    method: "catalog:password.signInPage",
    params: { url: "https://account.proton.me:444/", hosts: ["account.proton.me"] },
  },
  {
    name: "password-sign-in-credentials",
    method: "catalog:password.signInPage",
    params: { url: "https://u:p@account.proton.me/", hosts: ["account.proton.me"] },
  },
  {
    name: "password-sign-in-other-host",
    method: "catalog:password.signInPage",
    params: { url: "https://evil.example/", hosts: ["account.proton.me"] },
  },
  {
    name: "password-sign-in-null",
    method: "catalog:password.signInPage",
    params: { url: null, hosts: ["account.proton.me"] },
  },
];

const sample = (
  name: string,
  method: string,
  params: unknown,
  result: unknown,
): Omit<CatalogFixture, "format" | "events"> => ({
  name,
  source: "sample",
  method,
  params,
  outcome: { result },
});

const samples = [
  sample("password-op-version-ok", "catalog:password.opVersionSupported", { output: "2.30.1\n" }, true),
  sample("password-op-version-min", "catalog:password.opVersionSupported", { output: "2.18.0" }, true),
  sample("password-op-version-old", "catalog:password.opVersionSupported", { output: "2.17.9" }, false),
  sample("password-op-version-next-major", "catalog:password.opVersionSupported", { output: "3.0.0" }, true),
  sample("password-op-version-garbage", "catalog:password.opVersionSupported", { output: "op version" }, false),
  sample(
    "password-op-label-both",
    "catalog:password.opAccountLabel",
    { account: { account_uuid: "U1", email: "a@b.c", url: "my.1password.com" } },
    "a@b.c (my.1password.com)",
  ),
  sample(
    "password-op-label-email",
    "catalog:password.opAccountLabel",
    { account: { account_uuid: "U1", email: "a@b.c" } },
    "a@b.c",
  ),
  sample(
    "password-op-label-url",
    "catalog:password.opAccountLabel",
    { account: { account_uuid: "U1", url: "my.1password.com" } },
    "my.1password.com",
  ),
  sample("password-op-label-uuid", "catalog:password.opAccountLabel", { account: { account_uuid: "U1" } }, "U1"),
  sample(
    "password-proton-failure-plan",
    "catalog:password.protonFailure",
    { stdout: "", stderr: "Your account is not yet allowed to use our CLI" },
    {
      code: "plan",
      message:
        "Your Proton plan does not include the Proton Pass CLI. It needs a Proton plan that includes Pass Plus. Change the plan, then connect again.",
    },
  ),
  sample(
    "password-proton-failure-expired",
    "catalog:password.protonFailure",
    { stdout: "Invalid or expired personal access token", stderr: "" },
    { code: "expired", message: "The Proton Pass access ended. Connect again." },
  ),
  sample(
    "password-proton-failure-extra",
    "catalog:password.protonFailure",
    { stdout: "", stderr: "Incorrect extra password" },
    { code: "extra-password", message: "The extra password is not correct. Enter it again." },
  ),
  sample(
    "password-proton-failure-other",
    "catalog:password.protonFailure",
    { stdout: "boom", stderr: "" },
    { code: null, message: "Could not connect Proton Pass. Connect again." },
  ),
  sample(
    "password-proton-key-ok",
    "catalog:password.protonAccessKey",
    { value: "  pst_abc123::secretpart " },
    "pst_abc123::secretpart",
  ),
  sample(
    "password-proton-key-prefixed",
    "catalog:password.protonAccessKey",
    { value: "PROTON_PASS_PERSONAL_ACCESS_TOKEN= pst_abc::xyz" },
    "pst_abc::xyz",
  ),
  sample("password-proton-key-bad", "catalog:password.protonAccessKey", { value: "abc::xyz" }, null),
  sample(
    "password-proton-env",
    "catalog:password.protonEnv",
    {
      parent: { HOME: "/h", PATH: "/bin", SECRET: "no", TMPDIR: "/t", USERPROFILE: "" },
      extra: { PROTON_PASS_KEY_PROVIDER: "env" },
    },
    {
      PROTON_PASS_NO_UPDATE_CHECK: "1",
      PROTON_PASS_DISABLE_TELEMETRY: "1",
      HOME: "/h",
      PATH: "/bin",
      TMPDIR: "/t",
      PROTON_PASS_KEY_PROVIDER: "env",
    },
  ),
  sample(
    "plugin-validate-sample-catalog",
    "catalog:plugins.validate",
    { root: "tests/conformance/catalog-data/plugin-catalog" },
    [],
  ),
  sample("plugin-validate-missing-root", "catalog:plugins.validate", { root: "tests/conformance/catalog-data/nope" }, [
    "catalog.json is missing or not JSON",
  ]),
];

function load(): CatalogFixture[] {
  if (!existsSync(fixtureDir)) return [];
  return readdirSync(fixtureDir)
    .filter((file) => file.startsWith("catalog-") && file.endsWith(".json"))
    .sort()
    .map((file) => JSON.parse(readFileSync(join(fixtureDir, file), "utf8")) as CatalogFixture);
}

describe("catalog conformance fixtures", () => {
  if (process.env.CATALOG_WRITE_FIXTURES === "1") {
    it("writes the fixtures", async () => {
      mkdirSync(fixtureDir, { recursive: true });
      let index = 0;
      const write = (fixture: Omit<CatalogFixture, "format" | "events">) => {
        index += 1;
        const file = `catalog-${String(index).padStart(3, "0")}-${fixture.name}.json`;
        writeFileSync(join(fixtureDir, file), `${JSON.stringify({ format: 1, ...fixture, events: [] }, null, 2)}\n`);
      };
      for (const entry of recorded)
        write({ ...entry, source: "recorded", outcome: await outcomeOf(entry.method, entry.params) });
      for (const entry of samples) write(entry);
    });
    return;
  }

  it("has fixtures", () => {
    expect(load().length).toBeGreaterThanOrEqual(100);
  });

  it("recorded fixtures match what the TypeScript code returns now", async () => {
    const problems: string[] = [];
    for (const fixture of load().filter((f) => f.source === "recorded")) {
      const now = await outcomeOf(fixture.method, fixture.params);
      const same =
        "error" in fixture.outcome
          ? "error" in now && now.error.code === fixture.outcome.error.code
          : "result" in now &&
            JSON.stringify(sortKeys(now.result)) === JSON.stringify(sortKeys(fixture.outcome.result));
      if (!same) problems.push(`${fixture.name}: got ${JSON.stringify(now)}`);
    }
    expect(problems).toEqual([]);
  });
});

function sortKeys(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(sortKeys);
  if (typeof value === "object" && value !== null)
    return Object.fromEntries(
      Object.entries(value as P)
        .sort(([a], [b]) => (a < b ? -1 : 1))
        .map(([k, v]) => [k, sortKeys(v)]),
    );
  return value;
}
