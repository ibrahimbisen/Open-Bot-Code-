import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname, extname, join, relative, resolve, sep } from "node:path";
import { isDynamicRecord } from "@codebot/contracts/runtime-values";
import {
  VELM_PAGE_POLICY,
  VELM_STAGE_ENTRY,
  VELM_STAGE_FOLDER,
  VELM_STAGE_KIND,
  VELM_STAGE_MANIFEST,
  VELM_STAGE_REQUIRED_FILES,
  VELM_STAGE_VERSION,
  type VelmStageFile,
  type VelmStageManifest,
} from "../src/renderer/src/features/velm/velm-stage";

const ROOT = resolve(import.meta.dirname, "..");
const STAGE_TARGET = join(ROOT, "src", "renderer", "public", VELM_STAGE_FOLDER);
const DEFAULT_SOURCE = resolve(ROOT, "..", "velm", "web", "dist");
const SOURCE_ENV = "CODEBOT_VELM_WEB_DIST";
const SERVED_EXTENSIONS = new Set([
  ".html",
  ".js",
  ".mjs",
  ".css",
  ".wasm",
  ".woff2",
  ".woff",
  ".ttf",
  ".svg",
  ".png",
  ".webp",
  ".ico",
  ".json",
  ".txt",
  ".map",
]);
const PRIVATE_FOLDERS = new Set(["blobs"]);
const PRIVATE_FILES = new Set(["board.bin", "probe.html"]);
const MAX_FILE_BYTES = 64 * 1024 * 1024;
const MAX_TOTAL_BYTES = 256 * 1024 * 1024;
const COMMIT_STAMP = /^(?:[0-9a-f]{7,40}(?:-dirty)?|unknown)$/u;
const STAGE_IGNORE = "*\n";
const STAGE_LINT_CONFIG = `${JSON.stringify({ root: false, extends: "//", files: { includes: ["!**"] } }, null, 2)}\n`;
const WORK_PREFIX = `.${VELM_STAGE_FOLDER}-staging-`;

interface PlannedFile extends VelmStageFile {
  readonly content: Buffer;
}

interface VelmStagePlan {
  readonly files: readonly PlannedFile[];
  readonly velmCommit: string | null;
  readonly missing: readonly string[];
}

function servedPaths(source: string, folder: string): string[] {
  return readdirSync(folder, { withFileTypes: true }).flatMap((entry) => {
    if (entry.name.startsWith(".") || entry.isSymbolicLink()) return [];
    const path = join(folder, entry.name);
    if (entry.isDirectory()) return PRIVATE_FOLDERS.has(entry.name) ? [] : servedPaths(source, path);
    if (!entry.isFile() || PRIVATE_FILES.has(entry.name)) return [];
    if (!SERVED_EXTENSIONS.has(extname(entry.name).toLowerCase())) return [];
    return [relative(source, path).split(sep).join("/")];
  });
}

function readCommit(source: string): string | null {
  const stamp = join(source, "version.txt");
  if (!existsSync(stamp)) return null;
  const commit = readFileSync(stamp, "utf8").split("\n")[0]?.trim() ?? "";
  return COMMIT_STAMP.test(commit) ? commit : null;
}

const POLICY_META = /<meta\b[^>]*\bhttp-equiv\s*=\s*["']?content-security-policy["']?[^>]*>/giu;
const HEAD_OPEN = /<head(?:\s[^>]*)?>/iu;
const DOCTYPE = /^\s*<!doctype[^>]*>/iu;

export function withVelmPagePolicy(html: string): string {
  const meta = `<meta http-equiv="Content-Security-Policy" content="${VELM_PAGE_POLICY}">`;
  let placed = false;
  const replaced = html.replace(POLICY_META, () => {
    if (placed) return "";
    placed = true;
    return meta;
  });
  if (placed) return replaced;
  const head = HEAD_OPEN.exec(html);
  if (head) return `${html.slice(0, head.index + head[0].length)}\n${meta}${html.slice(head.index + head[0].length)}`;
  const doctype = DOCTYPE.exec(html);
  if (doctype) return `${doctype[0]}\n${meta}${html.slice(doctype[0].length)}`;
  return `${meta}\n${html}`;
}

function servedContent(path: string, from: string): Buffer {
  const bytes = readFileSync(from);
  if (bytes.length > MAX_FILE_BYTES) throw new Error(`${path} is larger than ${MAX_FILE_BYTES} bytes.`);
  if (extname(path).toLowerCase() !== ".html") return bytes;
  return Buffer.from(withVelmPagePolicy(bytes.toString("utf8")), "utf8");
}

export function planVelmStage(source: string): VelmStagePlan {
  const paths = existsSync(source) ? servedPaths(source, source).sort() : [];
  let total = 0;
  const files = paths.map((path): PlannedFile => {
    const content = servedContent(path, join(source, ...path.split("/")));
    total += content.length;
    return { path, content, bytes: content.length, sha256: createHash("sha256").update(content).digest("hex") };
  });
  if (total > MAX_TOTAL_BYTES) throw new Error(`The Velm web build is larger than ${MAX_TOTAL_BYTES} bytes.`);
  const missing = VELM_STAGE_REQUIRED_FILES.filter((required) => !paths.includes(required));
  return { files, velmCommit: readCommit(source), missing };
}

function hasStageKind(manifest: unknown): boolean {
  return isDynamicRecord(manifest) && manifest.kind === VELM_STAGE_KIND;
}

function isStaged(target: string): boolean {
  try {
    return hasStageKind(JSON.parse(readFileSync(join(target, VELM_STAGE_MANIFEST), "utf8")));
  } catch {
    return false;
  }
}

function isInside(path: string, folder: string): boolean {
  const between = relative(folder, path);
  return between === "" || (!between.startsWith("..") && !between.startsWith(sep) && !/^[a-z]:/iu.test(between));
}

function removeLeftoverWork(parent: string): void {
  if (!existsSync(parent)) return;
  for (const entry of readdirSync(parent)) {
    if (entry.startsWith(WORK_PREFIX)) rmSync(join(parent, entry), { recursive: true, force: true });
  }
}

export function stageVelmWeb(source: string, target: string): VelmStageManifest {
  const from = resolve(source);
  const to = resolve(target);
  if (isInside(from, to) || isInside(to, from)) throw new Error("The Velm web build and the stage folder overlap.");
  const plan = planVelmStage(from);
  if (plan.missing.length > 0) {
    throw new Error(
      `${from} has no ${plan.missing.join(", ")}. Build the Velm web client first (scripts/build-web.sh).`,
    );
  }
  if (existsSync(to) && !isStaged(to)) throw new Error(`${to} exists and is not a staged Velm web build.`);
  const parent = dirname(to);
  mkdirSync(parent, { recursive: true });
  removeLeftoverWork(parent);
  const work = join(parent, `${WORK_PREFIX}${process.pid}`);
  mkdirSync(work, { recursive: true });
  writeFileSync(join(work, ".gitignore"), STAGE_IGNORE);
  writeFileSync(join(work, "biome.json"), STAGE_LINT_CONFIG);
  for (const file of plan.files) {
    const copy = join(work, ...file.path.split("/"));
    mkdirSync(dirname(copy), { recursive: true });
    writeFileSync(copy, file.content);
  }
  const manifest: VelmStageManifest = {
    kind: VELM_STAGE_KIND,
    version: VELM_STAGE_VERSION,
    entry: VELM_STAGE_ENTRY,
    velmCommit: plan.velmCommit,
    files: plan.files.map(({ path, bytes, sha256 }) => ({ path, bytes, sha256 })),
  };
  writeFileSync(join(work, VELM_STAGE_MANIFEST), `${JSON.stringify(manifest, null, 2)}\n`);
  rmSync(to, { recursive: true, force: true });
  renameSync(work, to);
  return manifest;
}

export function clearVelmStage(target: string): boolean {
  if (!existsSync(target)) return false;
  if (!isStaged(target)) throw new Error(`${target} is not a staged Velm web build. It is left alone.`);
  rmSync(target, { recursive: true, force: true });
  return true;
}

function argument(name: string): string | undefined {
  const index = process.argv.indexOf(name);
  return index >= 0 ? process.argv[index + 1] : undefined;
}

function megabytes(files: readonly VelmStageFile[]): string {
  return (files.reduce((sum, file) => sum + file.bytes, 0) / (1024 * 1024)).toFixed(1);
}

function main(): void {
  try {
    if (process.argv.includes("--clean")) {
      const removed = clearVelmStage(STAGE_TARGET);
      process.stdout.write(`velm-web: ${removed ? `removed ${relative(ROOT, STAGE_TARGET)}` : "nothing was staged"}\n`);
      return;
    }
    const source = resolve(argument("--source") ?? process.env[SOURCE_ENV] ?? DEFAULT_SOURCE);
    if (!existsSync(join(source, VELM_STAGE_ENTRY))) {
      process.stderr.write(
        `velm-web: ${source} has no Velm web build. Run scripts/build-web.sh in the Velm repo, or pass --source.\n`,
      );
      if (process.argv.includes("--require")) process.exit(1);
      return;
    }
    const manifest = stageVelmWeb(source, STAGE_TARGET);
    const commit = manifest.velmCommit ? `, Velm ${manifest.velmCommit}` : "";
    process.stdout.write(
      `velm-web: ${manifest.files.length} files (${megabytes(manifest.files)} MiB${commit}) -> ${relative(ROOT, STAGE_TARGET)}\n`,
    );
  } catch (error) {
    process.stderr.write(`velm-web: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exit(1);
  }
}

if (import.meta.main) main();
