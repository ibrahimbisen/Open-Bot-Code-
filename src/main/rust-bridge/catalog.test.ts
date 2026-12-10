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
import { AGENT_PROVIDER_DESCRIPTORS } from "@codebot/contracts/agent-providers";
import {
  type AgentTemplateSnapshot,
  agentTemplateSnapshotProblem,
  isAgentTemplateSnapshot,
} from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { zipSync } from "fflate";
import { describe, expect, it } from "vitest";
import { homeSkillTagSlug, listHomeSkills, skillFolderNames, userSkillFolderNames } from "../../backend/home-skills";
import { memoryPromptLine, memorySitesForHost, normalizeMemorySite } from "../../backend/memory-store";
import { websiteMatchesOrigin } from "../../backend/password-vault";
import { readSkillFrontmatter } from "../../backend/skill-frontmatter";
// biome-ignore lint/style/noRestrictedImports: the fixtures pin the renderer helper that builds the plugin MCP config.
import { createPluginAppConfig } from "../../renderer/src/features/settings/marketplace-plugin-catalog";
import { imageMimeType, releasedRoutineSchedule, validTimezone } from "../agent-marketplace-service";
import { agentTemplateSecretFields } from "../agent-template-service";
import { catalogPluginSlug, loadCatalogPluginServers } from "../analytics-plugin-catalog";
import { accountLabel, cliVersionSupported } from "../onepassword-connector-service";
import { allowedSignInPage } from "../password-managers/password-managers-service";
import {
  cliFailure,
  createdAccessKey,
  isActive,
  loginDetails,
  loginPassword,
  protonPassAccessKey,
  vaultNames,
  vaultShareIds,
} from "../password-managers/proton-pass-driver";
import { listFolderSkills, listHomeFolderSkills } from "../skill-folder-discovery";
import { inspectArchive, inspectSkillMarkdown, isUnsafeArchivePath, readSkillArchive } from "../skill-package";
import {
  onCatalogFallback,
  resolveCatalogProbeBinary,
  rustCatalogReady,
  rustCatalogSync,
  stopRustCatalog,
} from "./catalog";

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

async function withHome<T>(home: string, run: () => Promise<T>): Promise<T> {
  const saved = { HOME: process.env.HOME, USERPROFILE: process.env.USERPROFILE };
  process.env.HOME = home;
  process.env.USERPROFILE = home;
  try {
    return await run();
  } finally {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
}

function archiveWire(bytes: Uint8Array) {
  const archive = readSkillArchive(bytes);
  return {
    files: Object.entries(archive.files).map(([name, data]) => [name, b64(data)]),
    executable: [...archive.executable],
  };
}

function protonFailure(stdout: string, stderr: string) {
  const failure = cliFailure({ code: 1, stdout, stderr }).cause as { message: string; code: string | null };
  return { code: failure.code, message: failure.message };
}

async function runTs(method: string, params: unknown): Promise<unknown> {
  const p = params as P;
  switch (method) {
    case "catalog:skills.readArchive":
      return archiveWire(new Uint8Array(Buffer.from(p.base64 as string, "base64")));
    case "catalog:skills.listHome":
      return withHome(p.home as string, () => Effect.runPromise(listHomeSkills()));
    case "catalog:skills.folderNames":
      return [...(await Effect.runPromise(skillFolderNames(p.directory as string)))];
    case "catalog:skills.userFolderNames":
      return Effect.runPromise(userSkillFolderNames(p.directory as string));
    case "catalog:skills.listFolder":
      return Effect.runPromise(
        listFolderSkills(
          { provider: p.provider as never, workspacePath: p.workspace as string },
          new Set(p.exclude as string[]),
        ),
      );
    case "catalog:skills.listHomeFolder":
      return withHome(p.home as string, () => Effect.runPromise(listHomeFolderSkills(new Set(p.exclude as string[]))));
    case "catalog:skills.providers":
      return {
        providers: AGENT_PROVIDER_DESCRIPTORS.map((descriptor) => ({
          id: descriptor.id,
          cliName: descriptor.cliName,
          skillFolders: [...descriptor.skillFolders],
        })),
        workspaceFolders: [...new Set(AGENT_PROVIDER_DESCRIPTORS.flatMap((descriptor) => descriptor.skillFolders))],
      };
    case "catalog:agents.isSnapshot":
      return isAgentTemplateSnapshot(p.snapshot);
    case "catalog:agents.secretFields":
      return agentTemplateSecretFields(p.snapshot as AgentTemplateSnapshot);
    case "catalog:agents.validTimezone":
      return validTimezone(p.timezone as string);
    case "catalog:agents.releasedSchedule":
      return releasedRoutineSchedule(p.schedule);
    case "catalog:password.opVersionSupported":
      return cliVersionSupported(p.output as string);
    case "catalog:password.opAccountLabel":
      return accountLabel(p.account as never);
    case "catalog:password.protonFailure":
      return protonFailure(p.stdout as string, p.stderr as string);
    case "catalog:password.protonAccessKey":
      return protonPassAccessKey(p.value as string);
    case "catalog:password.protonVaultNames":
      return vaultNames(p.output as string);
    case "catalog:password.protonShareIds":
      return vaultShareIds(p.output as string);
    case "catalog:password.protonCreatedKey":
      return createdAccessKey(p.output as string);
    case "catalog:password.protonItemActive":
      return isActive(p.state);
    case "catalog:password.protonLoginDetails":
      return loginDetails(JSON.parse(p.output as string));
    case "catalog:password.protonLoginPassword":
      return loginPassword(JSON.parse(p.output as string));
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

interface RawEntry {
  name: Uint8Array;
  data: Uint8Array;
  flags?: number;
  os?: number;
  attrs?: number;
}

function rawZip(entries: RawEntry[], cut = 0): string {
  const local: number[] = [];
  const central: number[] = [];
  const u16 = (out: number[], value: number) => out.push(value & 0xff, (value >>> 8) & 0xff);
  const u32 = (out: number[], value: number) => {
    u16(out, value & 0xffff);
    u16(out, Math.floor(value / 65536) & 0xffff);
  };
  for (const entry of entries) {
    const offset = local.length;
    u32(local, 0x04034b50);
    u16(local, 20);
    u16(local, entry.flags ?? 0);
    u16(local, 0);
    u32(local, 0);
    u32(local, 0);
    u32(local, entry.data.length);
    u32(local, entry.data.length);
    u16(local, entry.name.length);
    u16(local, 0);
    local.push(...entry.name, ...entry.data);
    u32(central, 0x02014b50);
    central.push(20, entry.os ?? 0);
    u16(central, 20);
    u16(central, entry.flags ?? 0);
    u16(central, 0);
    u32(central, 0);
    u32(central, 0);
    u32(central, entry.data.length);
    u32(central, entry.data.length);
    u16(central, entry.name.length);
    u16(central, 0);
    u16(central, 0);
    u16(central, 0);
    u16(central, 0);
    u32(central, entry.attrs ?? 0);
    u32(central, offset);
    central.push(...entry.name);
  }
  const out = [...local, ...central];
  u32(out, 0x06054b50);
  u16(out, 0);
  u16(out, 0);
  u16(out, entries.length);
  u16(out, entries.length);
  u32(out, central.length);
  u32(out, local.length);
  u16(out, 0);
  return b64(Uint8Array.from(out.slice(0, out.length - cut)));
}

const utf8 = (value: string) => text.encode(value);
const latin1 = (value: string) => Uint8Array.from(Buffer.from(value, "latin1"));
const skillEntry = (name = "SKILL.md", markdown = skillMarkdown("pack", "A pack.")): RawEntry => ({
  name: utf8(name),
  data: utf8(markdown),
});
const executableAttrs = 0o100755 * 65536;
const defaultLocale = new Intl.Collator().resolvedOptions().locale;
const homeRoot = "tests/conformance/catalog-data/home";
const workspaceRoot = "tests/conformance/catalog-data/workspace";
const homeSkills = `${homeRoot}/.agents/skills`;
const routine = (over: P = {}) => ({
  name: "Daily",
  instruction: "Check mail.",
  active: true,
  schedule: { kind: "daily", time: "09:30" },
  ...over,
});
const loginView = JSON.stringify({
  item: {
    id: "i1",
    content: {
      title: "Example",
      content: {
        Login: {
          email: "me@example.com",
          username: "",
          password: "hunter2",
          urls: ["https://example.com", 5, "https://login.example.com"],
          totp_uri: "otpauth://totp/x",
        },
      },
      extra_fields: [{ name: "username", content: { username: "nested-user" } }],
    },
  },
});

const later: Array<{ name: string; method: string; params: unknown }> = [
  {
    name: "skill-read-archive-flat",
    method: "catalog:skills.readArchive",
    params: { base64: zip({ "SKILL.md": skillMarkdown("pack", "A pack."), "notes/a.txt": "a", "b.txt": "b" }) },
  },
  {
    name: "skill-read-archive-wrapper",
    method: "catalog:skills.readArchive",
    params: { base64: zip({ "pack/SKILL.md": skillMarkdown("pack", "A pack."), "pack/run.sh": "echo" }) },
  },
  {
    name: "skill-read-archive-executable-unix",
    method: "catalog:skills.readArchive",
    params: {
      base64: rawZip([
        skillEntry(),
        { name: utf8("run.sh"), data: utf8("echo"), os: 3, attrs: executableAttrs },
        { name: utf8("osx.sh"), data: utf8("echo"), os: 19, attrs: executableAttrs },
        { name: utf8("dos.sh"), data: utf8("echo"), os: 0, attrs: executableAttrs },
        { name: utf8("plain.sh"), data: utf8("echo"), os: 3, attrs: 0o100644 * 65536 },
      ]),
    },
  },
  {
    name: "skill-read-archive-latin1-name",
    method: "catalog:skills.readArchive",
    params: { base64: rawZip([skillEntry(), { name: latin1("café.txt"), data: utf8("x") }]) },
  },
  {
    name: "skill-read-archive-utf8-flag",
    method: "catalog:skills.readArchive",
    params: { base64: rawZip([skillEntry(), { name: utf8("café.txt"), data: utf8("x"), flags: 0x800 }]) },
  },
  {
    name: "skill-read-archive-utf8-without-flag",
    method: "catalog:skills.readArchive",
    params: { base64: rawZip([skillEntry(), { name: utf8("café.txt"), data: utf8("x") }]) },
  },
  {
    name: "skill-read-archive-key-order",
    method: "catalog:skills.readArchive",
    params: {
      base64: rawZip(
        ["10", "2", "b", "a", "1", "007", "SKILL.md"].map((name) =>
          name === "SKILL.md" ? skillEntry() : { name: utf8(name), data: utf8(name) },
        ),
      ),
    },
  },
  {
    name: "skill-read-archive-proto-entry",
    method: "catalog:skills.readArchive",
    params: { base64: rawZip([skillEntry(), { name: utf8("__proto__"), data: utf8("x") }]) },
  },
  {
    name: "skill-read-archive-wrapped-proto",
    method: "catalog:skills.readArchive",
    params: {
      base64: rawZip([
        skillEntry("w/SKILL.md"),
        { name: utf8("w/__proto__"), data: utf8("x"), os: 3, attrs: executableAttrs },
      ]),
    },
  },
  {
    name: "skill-read-archive-duplicate-names",
    method: "catalog:skills.readArchive",
    params: {
      base64: rawZip([
        { name: utf8("a.txt"), data: utf8("first") },
        skillEntry(),
        { name: utf8("a.txt"), data: utf8("second") },
      ]),
    },
  },
  {
    name: "skill-read-archive-backslash-names",
    method: "catalog:skills.readArchive",
    params: {
      base64: rawZip([
        skillEntry(),
        { name: utf8("dir\\file.txt"), data: utf8("x") },
        { name: utf8("dir/"), data: utf8("") },
      ]),
    },
  },
  {
    name: "skill-read-archive-only-folders",
    method: "catalog:skills.readArchive",
    params: { base64: rawZip([{ name: utf8("dir/"), data: utf8("") }]) },
  },
  {
    name: "skill-read-archive-truncated",
    method: "catalog:skills.readArchive",
    params: { base64: rawZip([skillEntry(), { name: utf8("a.txt"), data: utf8("x") }], 10) },
  },
  {
    name: "skill-read-archive-empty",
    method: "catalog:skills.readArchive",
    params: { base64: "" },
  },
  {
    name: "skill-inspect-archive-bom",
    method: "catalog:skills.inspectArchive",
    params: { base64: rawZip([skillEntry("SKILL.md", `\uFEFF${skillMarkdown("bom", "Has a BOM.")}`)]) },
  },
  {
    name: "skill-inspect-archive-not-utf8",
    method: "catalog:skills.inspectArchive",
    params: { base64: rawZip([{ name: utf8("SKILL.md"), data: Uint8Array.of(0x2d, 0x2d, 0x2d, 0xff, 0x0a) }]) },
  },
  {
    name: "skill-inspect-archive-latin1-files",
    method: "catalog:skills.inspectArchive",
    params: { base64: rawZip([skillEntry(), { name: latin1("über.txt"), data: utf8("x") }]) },
  },
  { name: "skill-list-home", method: "catalog:skills.listHome", params: { home: homeRoot } },
  { name: "skill-list-home-missing", method: "catalog:skills.listHome", params: { home: `${homeRoot}/nope` } },
  { name: "skill-folder-names", method: "catalog:skills.folderNames", params: { directory: homeSkills } },
  { name: "skill-folder-names-missing", method: "catalog:skills.folderNames", params: { directory: `${homeRoot}/x` } },
  { name: "skill-user-folder-names", method: "catalog:skills.userFolderNames", params: { directory: homeSkills } },
  ...["claude", "codex", "cursor", "copilot", "pi"].map((provider) => ({
    name: `skill-list-folder-${provider}`,
    method: "catalog:skills.listFolder",
    params: { workspace: workspaceRoot, provider, exclude: ["excluded-one"], locale: defaultLocale },
  })),
  {
    name: "skill-list-folder-missing-workspace",
    method: "catalog:skills.listFolder",
    params: { workspace: `${workspaceRoot}/nope`, provider: "claude", exclude: [], locale: defaultLocale },
  },
  {
    name: "skill-list-home-folder",
    method: "catalog:skills.listHomeFolder",
    params: { home: homeRoot, exclude: ["managed"] },
  },
  { name: "skill-providers", method: "catalog:skills.providers", params: {} },
  { name: "agent-is-snapshot-ok", method: "catalog:agents.isSnapshot", params: { snapshot: snapshot() } },
  {
    name: "agent-is-snapshot-routine",
    method: "catalog:agents.isSnapshot",
    params: { snapshot: snapshot({ routines: [routine()] }) },
  },
  {
    name: "agent-is-snapshot-once-routine",
    method: "catalog:agents.isSnapshot",
    params: { snapshot: snapshot({ routines: [routine({ schedule: { kind: "once", at: "2026-01-01T09:00:00Z" } })] }) },
  },
  {
    name: "agent-is-snapshot-no-hue",
    method: "catalog:agents.isSnapshot",
    params: { snapshot: { ...snapshot(), avatarHue: undefined } },
  },
  { name: "agent-is-snapshot-not-object", method: "catalog:agents.isSnapshot", params: { snapshot: ["x"] } },
  {
    name: "agent-secret-fields",
    method: "catalog:agents.secretFields",
    params: {
      snapshot: snapshot({
        routines: [routine({ name: 'Mail "check"' })],
        skills: [
          { kind: "embedded", slug: "s1", name: "Helper Skill", markdown: "body" },
          { kind: "marketplace", skillId: "a", versionId: "b", slug: "s2", name: "M", version: 1 },
        ],
      }),
    },
  },
  ...[
    "America/New_York",
    "america/new_york",
    "UTC",
    "utc",
    "Etc/GMT+5",
    "Etc/GMT+13",
    "US/Pacific",
    "Asia/Calcutta",
    "Europe/Kyiv",
    "SystemV/AST4",
    "sYSTEMv/ast4",
    "PST",
    "US/Pacific-New",
    "Canada/East-Saskatchewan",
    "Etc/Unknown",
    "Factory",
    "+05:30",
    "-08:00",
    "+0530",
    "+05",
    "+5",
    "+24:00",
    "+23:59",
    "+05:30:00",
    "\u221205:00",
    "Z",
    "",
    " UTC",
    "Asia/Riyadh87",
    "Local",
  ].map((timezone, i) => ({
    name: `agent-timezone-${String(i).padStart(2, "0")}`,
    method: "catalog:agents.validTimezone",
    params: { timezone },
  })),
  ...[
    { kind: "hourly", minute: 5 },
    { kind: "hourly", minute: 60 },
    { kind: "daily", time: "09:30" },
    { kind: "weekdays", time: "9:30" },
    { kind: "weekly", weekday: 6, time: "23:59" },
    { kind: "monthly", day: 31, time: "00:00" },
    { kind: "interval", amount: 15, unit: "minutes", anchorAt: "2026-01-01T09:00:00.000Z" },
    { kind: "interval", amount: 0, unit: "minutes", anchorAt: "2026-01-01T09:00:00.000Z" },
    { kind: "once", at: "2026-01-01T09:00:00.000Z" },
    { kind: "custom", expression: "0 9 * * 1" },
    { kind: "custom", expression: "" },
    { kind: "unknown" },
    "daily",
  ].map((schedule, i) => ({
    name: `agent-released-schedule-${String(i).padStart(2, "0")}`,
    method: "catalog:agents.releasedSchedule",
    params: { schedule },
  })),
  ...[
    "2.30.1\n",
    " 2.18 ",
    "2. 18",
    "0x2.0x12",
    "Infinity",
    "+3",
    "",
    "2",
    "2.18beta",
    "1.99.0",
    "\u00852.18",
    "2.1e1",
  ].map((output, i) => ({
    name: `password-op-version-recorded-${String(i).padStart(2, "0")}`,
    method: "catalog:password.opVersionSupported",
    params: { output },
  })),
  ...[
    { account_uuid: "U1", email: "a@b.c", url: "my.1password.com" },
    { account_uuid: "U1", email: "", url: "my.1password.com" },
    { account_uuid: "U1", email: "a@b.c", url: "" },
    { account_uuid: "U1", url: "" },
    { account_uuid: "U1" },
  ].map((account, i) => ({
    name: `password-op-label-recorded-${i}`,
    method: "catalog:password.opAccountLabel",
    params: { account },
  })),
  ...[
    { stdout: "", stderr: "Error: Your account is not yet allowed to use our CLI" },
    { stdout: "INVALID OR EXPIRED PERSONAL ACCESS TOKEN", stderr: "" },
    { stdout: "", stderr: "Token is invalid, expired or has been deleted" },
    { stdout: "", stderr: "Incorrect extra password" },
    { stdout: "", stderr: "something else" },
  ].map((output, i) => ({
    name: `password-proton-failure-recorded-${i}`,
    method: "catalog:password.protonFailure",
    params: output,
  })),
  ...[
    "  pst_abc123::secretpart ",
    "PROTON_PASS_PERSONAL_ACCESS_TOKEN= pst_abc::xyz",
    "abc::xyz",
    "pst_a\uFEFFb::x",
    "pst_ab::x y",
    "\u0085pst_ab::xy",
  ].map((value, i) => ({
    name: `password-proton-key-recorded-${i}`,
    method: "catalog:password.protonAccessKey",
    params: { value },
  })),
  ...[
    JSON.stringify([
      { name: "Personal" },
      { title: "Work" },
      { name: null, title: "Fallback" },
      { name: 5, title: "T" },
      "x",
    ]),
    JSON.stringify({ count: 2, vaults: [{ name: "Shared with CodeBot" }, { name: "Other" }] }),
    JSON.stringify({ "10": [{ name: "First by index" }], vaults: [{ name: "Second" }] }),
    JSON.stringify({ vaults: "none" }),
    "not json",
  ].map((output, i) => ({
    name: `password-proton-vault-names-${i}`,
    method: "catalog:password.protonVaultNames",
    params: { output },
  })),
  ...[
    JSON.stringify([
      { share_id: "abc_DEF-123=" },
      { share_id: "bad id" },
      { share_id: 5 },
      { share_id: "x".repeat(257) },
    ]),
    JSON.stringify({ vaults: [{ share_id: "ok" }] }),
    "[",
  ].map((output, i) => ({
    name: `password-proton-share-ids-${i}`,
    method: "catalog:password.protonShareIds",
    params: { output },
  })),
  ...[
    JSON.stringify({ token: "pst_json::key" }),
    JSON.stringify({ token: "bad" }),
    'Created agent. Token: "pst_text::found"',
    "no key here",
    JSON.stringify({ token: "pst_json::key", note: "pst_other::key" }),
  ].map((output, i) => ({
    name: `password-proton-created-key-${i}`,
    method: "catalog:password.protonCreatedKey",
    params: { output },
  })),
  ...[{}, { state: null }, { state: 1 }, { state: 2 }, { state: "ACTIVE" }, { state: "trashed" }, { state: true }].map(
    (params, i) => ({ name: `password-proton-item-active-${i}`, method: "catalog:password.protonItemActive", params }),
  ),
  {
    name: "password-proton-login-details",
    method: "catalog:password.protonLoginDetails",
    params: { output: loginView },
  },
  {
    name: "password-proton-login-details-deep",
    method: "catalog:password.protonLoginDetails",
    params: {
      output: JSON.stringify({ a: { b: { c: { d: { e: { f: { g: { h: { i: { username: "too-deep" } } } } } } } } } }),
    },
  },
  {
    name: "password-proton-login-details-bad-json",
    method: "catalog:password.protonLoginDetails",
    params: { output: "{" },
  },
  {
    name: "password-proton-login-password",
    method: "catalog:password.protonLoginPassword",
    params: { output: loginView },
  },
  {
    name: "password-proton-login-password-empty",
    method: "catalog:password.protonLoginPassword",
    params: { output: JSON.stringify({ a: { password: "" }, b: { password: "later" } }) },
  },
  {
    name: "password-proton-login-password-order",
    method: "catalog:password.protonLoginPassword",
    params: { output: JSON.stringify({ z: { password: "z" }, "1": { password: "index-first" } }) },
  },
];

const laterSamples = [
  sample("password-op-find-nothing", "catalog:password.opFind", { pathEnv: "", extraDirs: [] }, []),
  sample(
    "password-op-find-managed-only",
    "catalog:password.opFind",
    { pathEnv: "", extraDirs: [], managed: "/managed/op" },
    ["/managed/op"],
  ),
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
      index = 200;
      for (const entry of later)
        write({ ...entry, source: "recorded", outcome: await outcomeOf(entry.method, entry.params) });
      for (const entry of laterSamples) write(entry);
    });
    return;
  }

  it("has fixtures", () => {
    expect(load().length).toBeGreaterThanOrEqual(100 + later.length);
  });

  it("recorded fixtures match what the TypeScript code returns now", async () => {
    expect(await replayProblems()).toEqual([]);
  });

  const probe = resolveCatalogProbeBinary();
  it.skipIf(!existsSync(probe))(
    "the switched callers return the recorded results through the Rust catalog",
    async () => {
      const saved = { flag: process.env.CODEBOT_RUST_CATALOG, probe: process.env.CODEBOT_CATALOG_PROBE_BIN };
      const fallbacks: string[] = [];
      process.env.CODEBOT_RUST_CATALOG = "1";
      process.env.CODEBOT_CATALOG_PROBE_BIN = probe;
      onCatalogFallback((method, error) => fallbacks.push(`${method}: ${String(error)}`));
      try {
        expect(await rustCatalogReady()).toBe(true);
        expect(rustCatalogSync("catalog:skills.slugify", { name: "Routed" })).toEqual({ value: "routed" });
        expect(await replayProblems()).toEqual([]);
        expect(fallbacks).toEqual([]);
      } finally {
        onCatalogFallback(null);
        await stopRustCatalog();
        for (const [key, value] of [
          ["CODEBOT_RUST_CATALOG", saved.flag],
          ["CODEBOT_CATALOG_PROBE_BIN", saved.probe],
        ] as const) {
          if (value === undefined) delete process.env[key];
          else process.env[key] = value;
        }
      }
    },
  );
});

async function replayProblems(): Promise<string[]> {
  const problems: string[] = [];
  for (const fixture of load().filter((f) => f.source === "recorded")) {
    const now = await outcomeOf(fixture.method, fixture.params);
    const same =
      "error" in fixture.outcome
        ? "error" in now && now.error.code === fixture.outcome.error.code
        : "result" in now && comparable(now.result) === comparable(fixture.outcome.result);
    if (!same) problems.push(`${fixture.name}: got ${JSON.stringify(now)}`);
  }
  return problems;
}

function comparable(value: unknown): string {
  const text = JSON.stringify(sortKeys(value));
  return process.platform === "win32" ? text.replaceAll("\\\\", "/") : text;
}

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
