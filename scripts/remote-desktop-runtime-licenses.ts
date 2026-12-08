import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, realpathSync, statSync } from "node:fs";
import { copyFile, mkdir, writeFile } from "node:fs/promises";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { createCodeBotLogger } from "@codebot/logging";
import { z } from "zod";

const logger = createCodeBotLogger("remote-desktop-runtime-licenses");

const THIRD_PARTY_LICENSE_INDEX = "THIRD-PARTY-LICENSES.json";
const VENDORED_LICENSE_ROOT = "vendor/remote-desktop/licenses";

type RuntimePlatform = "darwin" | "win32" | "linux";

interface ThirdPartyLicense {
  readonly component: string;
  readonly version: string;
  readonly license: string;
  readonly usedBy: string;
  readonly files: readonly string[];
}

interface ThirdPartyLicenseIndex {
  readonly target: string;
  readonly components: readonly ThirdPartyLicense[];
}

interface PendingLicense {
  component: string;
  version: string;
  license: string;
  usedBy: string;
  sources: { path: string; name: string }[];
}

const LICENSE_FILE = /^(licen[cs]e|copying|copyright|notice|unlicense|patents)([-._].*)?$/i;
const SKIPPED_DIRECTORIES = new Set([".git", "target", "node_modules", "test", "tests", "docs", "doc", "examples"]);

const FFMPEG_BUNDLE: Readonly<Record<string, { component: string; license: string; directory: string }>> = {
  libavcodec: { component: "FFmpeg", license: "GPL-2.0-or-later", directory: "ffmpeg" },
  libavutil: { component: "FFmpeg", license: "GPL-2.0-or-later", directory: "ffmpeg" },
  libswscale: { component: "FFmpeg", license: "GPL-2.0-or-later", directory: "ffmpeg" },
  libcbs: { component: "FFmpeg", license: "GPL-2.0-or-later", directory: "ffmpeg" },
  libx264: { component: "x264", license: "GPL-2.0-or-later", directory: "x264" },
  libx265: { component: "x265", license: "GPL-2.0-or-later", directory: "x265" },
  libhdr10plus: { component: "x265", license: "GPL-2.0-or-later", directory: "x265" },
  libSvtAv1Enc: { component: "SVT-AV1", license: "BSD-3-Clause-Clear", directory: "svt-av1" },
};

const FFMPEG_HEADERS = [
  { component: "AMF", license: "MIT", directory: "amf" },
  { component: "nv-codec-headers", license: "MIT", directory: "nv-codec-headers" },
  { component: "Vulkan-Headers", license: "Apache-2.0 OR MIT", directory: "vulkan-headers" },
];

const SUNSHINE_TOOLING_SUBMODULES = new Set([
  "packaging/linux/flatpak/deps/flatpak-builder-tools",
  "packaging/linux/flatpak/deps/shared-modules",
  "third-party/build-deps",
  "third-party/doxyconfig",
  "third-party/googletest",
]);

export class ThirdPartyLicenses {
  private readonly pending = new Map<string, PendingLicense>();
  readonly problems: string[] = [];

  constructor(
    private readonly platform: RuntimePlatform,
    private readonly sourceRoot: string,
  ) {}

  attempt(work: () => void): void {
    try {
      work();
    } catch (error) {
      this.problems.push(error instanceof Error ? error.message : String(error));
    }
  }

  add(entry: PendingLicense): void {
    const key = `${entry.usedBy}\u0000${entry.component}\u0000${entry.version}`;
    const existing = this.pending.get(key);
    if (!existing) {
      this.pending.set(key, { ...entry, sources: [...entry.sources] });
      return;
    }
    for (const source of entry.sources) {
      if (!existing.sources.some((item) => item.name === source.name)) existing.sources.push(source);
    }
  }

  addSpdxFallback(component: string, version: string, license: string, usedBy: string): void {
    const ids = spdxIdentifiers(license);
    if (ids.length === 0) throw new Error(`${component} ${version} (${usedBy}) has no licence file and no licence.`);
    const sources = ids.map((id) => {
      const path = resolve(this.sourceRoot, VENDORED_LICENSE_ROOT, "spdx", `${id}.txt`);
      if (!existsSync(path)) {
        throw new Error(
          `${component} ${version} (${usedBy}) uses ${id}, which has no licence text in ${VENDORED_LICENSE_ROOT}/spdx.`,
        );
      }
      return { path, name: `${id}.txt` };
    });
    this.add({ component, version, license, usedBy, sources });
  }

  addDirectory(component: string, version: string, license: string, usedBy: string, directory: string, depth = 0) {
    const sources = licenseFiles(directory, depth);
    if (sources.length === 0) {
      this.addSpdxFallback(component, version, license, usedBy);
      return;
    }
    this.add({ component, version, license, usedBy, sources });
  }

  async write(licensesRoot: string, target: string): Promise<ThirdPartyLicenseIndex> {
    const components: ThirdPartyLicense[] = [];
    for (const entry of [...this.pending.values()].sort(compareEntries)) {
      const folder = ["third-party", safeName(entry.usedBy), safeName(`${entry.component}-${entry.version}`)].join("/");
      const files: string[] = [];
      for (const source of entry.sources) {
        const file = `${folder}/${safeName(source.name)}`;
        await mkdir(join(licensesRoot, ...folder.split("/")), { recursive: true });
        await copyFile(source.path, join(licensesRoot, ...file.split("/")));
        if (!files.includes(file)) files.push(file);
      }
      components.push({
        component: entry.component,
        version: entry.version,
        license: entry.license,
        usedBy: entry.usedBy,
        files,
      });
    }
    const index = { target, components };
    await writeFile(join(licensesRoot, THIRD_PARTY_LICENSE_INDEX), `${JSON.stringify(index, null, 2)}\n`);
    return index;
  }

  addSunshineSubmodules(sunshineSource: string, submodules: Readonly<Record<string, string>>, required: string[]) {
    for (const path of required) {
      if (SUNSHINE_TOOLING_SUBMODULES.has(path)) continue;
      this.attempt(() => {
        const commit = submodules[path];
        if (!commit) throw new Error(`The Sunshine submodule ${path} is not pinned.`);
        const found = licenseFiles(join(sunshineSource, ...path.split("/")), 0);
        const sources =
          found.length > 0
            ? found
            : licenseFiles(resolve(this.sourceRoot, VENDORED_LICENSE_ROOT, "sunshine-submodules", basename(path)), 0);
        if (sources.length === 0) throw new Error(`The Sunshine submodule ${path} has no licence file.`);
        this.add({
          component: basename(path),
          version: commit.slice(0, 12),
          license: "see files",
          usedBy: "sunshine",
          sources,
        });
      });
    }
  }

  addFetchedSources(build: string): void {
    const deps = join(build, "_deps");
    if (!existsSync(deps)) return;
    for (const name of readdirSync(deps)) {
      if (!name.endsWith("-src")) continue;
      const component = name.slice(0, -"-src".length);
      this.attempt(() => {
        const sources = licenseFiles(join(deps, name), 0);
        if (sources.length === 0) throw new Error(`The Sunshine dependency ${component} has no licence file.`);
        this.add({ component, version: "fetched", license: "see files", usedBy: "sunshine", sources });
      });
    }
  }

  addFfmpegHeaders(): void {
    if (this.platform === "darwin") return;
    for (const header of FFMPEG_HEADERS) {
      this.attempt(() => this.addVendoredFfmpeg(header.component, header.license, header.directory));
    }
  }

  addLinkedArchives(mapFile: string, build: string): void {
    const archives = linkedArchives(readFileSync(mapFile, "utf8"), this.platform);
    if (archives.length === 0) throw new Error(`The Sunshine link map lists no static libraries: ${mapFile}.`);
    logger.info(`Static libraries in sunshine:\n${archives.join("\n")}`);
    const buildRoot = normalize(build);
    for (const linked of archives) this.attempt(() => this.addLinkedArchive(linked, build, buildRoot));
  }

  private addLinkedArchive(linked: string, build: string, buildRoot: string): void {
    const archive = isAbsolute(linked) ? linked : resolve(build, linked);
    const path = normalize(archive);
    const name = basename(archive).replace(/\.(a|lib)$/i, "");
    if (path.startsWith(normalize(join(build, "_deps", "ffmpeg")))) {
      const entry = FFMPEG_BUNDLE[name];
      if (!entry) throw new Error(`The FFmpeg bundle library ${name} has no licence recorded for it.`);
      this.addVendoredFfmpeg(entry.component, entry.license, entry.directory);
      return;
    }
    if (path.startsWith(buildRoot)) {
      const dependency = /[\\/]_deps[\\/]([^\\/]+)-build[\\/]/.exec(path)?.[1];
      if (dependency && !existsSync(join(build, "_deps", `${dependency}-src`))) {
        throw new Error(`The Sunshine dependency ${dependency} is linked but its source has no licence.`);
      }
      return;
    }
    if (isToolchainRuntime(path, this.platform)) return;
    this.addSystemArchive(archive);
  }

  private addVendoredFfmpeg(component: string, license: string, directory: string): void {
    const folder = resolve(this.sourceRoot, VENDORED_LICENSE_ROOT, "ffmpeg-bundle", directory);
    const sources = licenseFiles(folder, 0);
    if (sources.length === 0)
      throw new Error(`${VENDORED_LICENSE_ROOT}/ffmpeg-bundle/${directory} has no licence file.`);
    this.add({ component, version: "build-deps", license, usedBy: "sunshine", sources });
  }

  private addSystemArchive(archive: string): void {
    if (this.platform === "win32") {
      const unixPath = execFileSync("cygpath", ["-u", archive], { encoding: "utf8" }).trim();
      const owner = execFileSync("pacman", ["-Qqo", unixPath], { encoding: "utf8" }).trim();
      const version = execFileSync("pacman", ["-Q", owner], { encoding: "utf8" }).trim().split(" ")[1] ?? "";
      const files = execFileSync("pacman", ["-Qql", owner], { encoding: "utf8" })
        .split("\n")
        .filter((line) => line.includes("/share/licenses/") && !line.endsWith("/"))
        .map((line) => execFileSync("cygpath", ["-w", line], { encoding: "utf8" }).trim());
      const license = pacmanField(owner, "Licenses");
      if (files.length === 0) {
        const vendored = resolve(
          this.sourceRoot,
          VENDORED_LICENSE_ROOT,
          "msys2",
          owner.replace(/^mingw-w64-ucrt-x86_64-/, ""),
        );
        const sources = licenseFiles(vendored, 0);
        if (sources.length > 0) this.add({ component: owner, version, license, usedBy: "sunshine", sources });
        else this.addSpdxFallback(owner, version, license, "sunshine");
        return;
      }
      this.add({ component: owner, version, license, usedBy: "sunshine", sources: uniqueSources(files) });
      return;
    }
    if (this.platform === "linux") {
      const owner = execFileSync("dpkg", ["-S", realpathSync(archive)], { encoding: "utf8" })
        .split(":")[0]
        ?.trim();
      if (!owner) throw new Error(`No package owns ${archive}.`);
      const version = execFileSync("dpkg-query", ["-W", owner], { encoding: "utf8" }).trim().split("\t")[1] ?? "";
      const copyright = `/usr/share/doc/${owner}/copyright`;
      if (!existsSync(copyright)) throw new Error(`${owner} has no ${copyright}.`);
      this.add({
        component: owner,
        version,
        license: "see files",
        usedBy: "sunshine",
        sources: [{ path: copyright, name: "copyright" }],
      });
      return;
    }
    const keg = homebrewKeg(realpathSync(archive));
    if (!keg) throw new Error(`${archive} is not from Homebrew, so its licence is unknown.`);
    const sources = licenseFiles(keg.root, 0);
    if (sources.length === 0) throw new Error(`The Homebrew package ${keg.name} has no licence file.`);
    this.add({ component: keg.name, version: keg.version, license: "see files", usedBy: "sunshine", sources });
  }
}

const SUNSHINE_REQUIRED = [/^boost$/, /^FFmpeg$/, /^x264$/, /^x265$/, /^SVT-AV1$/, /^moonlight-common-c$/];

const REQUIRED_COMPONENTS: Readonly<Record<RuntimePlatform, readonly { usedBy: string; pattern: RegExp }[]>> = {
  darwin: [...SUNSHINE_REQUIRED, /^vue$/].map((pattern) => ({ usedBy: "sunshine", pattern })),
  win32: [...SUNSHINE_REQUIRED, /-openssl$/, /-opus$/, /-miniupnpc$/].map((pattern) => ({
    usedBy: "sunshine",
    pattern,
  })),
  linux: SUNSHINE_REQUIRED.map((pattern) => ({ usedBy: "sunshine", pattern })),
};

const MOONLIGHT_REQUIRED = [/^openssl-src$/, /^moonlight-common-sys$/];

export function verifyThirdPartyLicenses(
  distributionRoot: string,
  target: string,
  platform: RuntimePlatform,
): string[] {
  const licensesRoot = join(distributionRoot, "licenses");
  const indexPath = join(licensesRoot, THIRD_PARTY_LICENSE_INDEX);
  if (!existsSync(indexPath)) return [`licenses/${THIRD_PARTY_LICENSE_INDEX}`];
  const index = licenseIndexSchema.parse(JSON.parse(readFileSync(indexPath, "utf8")));
  const problems: string[] = [];
  if (index.target !== target) problems.push(`${THIRD_PARTY_LICENSE_INDEX} is for ${index.target}, not ${target}`);
  for (const entry of index.components) {
    if (entry.files.length === 0) problems.push(`${entry.usedBy}/${entry.component} has no licence file`);
    for (const file of entry.files) {
      const path = join(licensesRoot, ...file.split("/"));
      if (!existsSync(path) || statSync(path).size === 0) problems.push(`licenses/${file}`);
    }
  }
  const required = [
    ...REQUIRED_COMPONENTS[platform],
    ...MOONLIGHT_REQUIRED.map((pattern) => ({ usedBy: "moonlight-web-stream", pattern })),
  ];
  for (const { usedBy, pattern } of required) {
    if (!index.components.some((entry) => entry.usedBy === usedBy && pattern.test(entry.component))) {
      problems.push(`the ${usedBy} licence of ${pattern.source.replace(/[\^$]/g, "")}`);
    }
  }
  const crates = index.components.filter((entry) => entry.usedBy === "moonlight-web-stream").length;
  if (crates < 50) problems.push(`the licences of the Moonlight Web crates (only ${crates} found)`);
  return problems;
}

export function collectCargoLicenses(
  licenses: ThirdPartyLicenses,
  source: string,
  triple: string,
  env: NodeJS.ProcessEnv,
) {
  const metadata = cargoMetadataSchema.parse(
    JSON.parse(
      execFileSync("cargo", ["metadata", "--format-version", "1", "--locked", "--filter-platform", triple], {
        cwd: source,
        env,
        encoding: "utf8",
        maxBuffer: 256 * 1024 * 1024,
      }),
    ),
  );
  for (const crate of shippedCrates(metadata)) licenses.attempt(() => addCrate(licenses, crate));
}

function addCrate(licenses: ThirdPartyLicenses, crate: CargoPackage): void {
  const directory = dirname(crate.manifest_path);
  const depth = /-(sys|src)$/.test(crate.name) ? 4 : 0;
  const sources = licenseFiles(directory, depth);
  if (crate.license_file) {
    const path = resolve(directory, crate.license_file);
    if (existsSync(path) && !sources.some((item) => item.path === path)) sources.push({ path, name: basename(path) });
  }
  if (sources.length === 0) {
    licenses.addSpdxFallback(crate.name, crate.version, crate.license ?? "", "moonlight-web-stream");
    return;
  }
  licenses.add({
    component: crate.name,
    version: crate.version,
    license: crate.license ?? "see files",
    usedBy: "moonlight-web-stream",
    sources,
  });
}

export function collectNpmLicenses(licenses: ThirdPartyLicenses, source: string, usedBy: string) {
  const lock = npmLockSchema.parse(JSON.parse(readFileSync(join(source, "package-lock.json"), "utf8")));
  for (const [key, entry] of Object.entries(lock.packages ?? {})) {
    if (!key.startsWith("node_modules/") || entry.dev || entry.devOptional) continue;
    const directory = join(source, ...key.split("/"));
    const name = key.slice(key.lastIndexOf("node_modules/") + "node_modules/".length);
    if (!existsSync(directory) && entry.optional) continue;
    licenses.attempt(() => {
      if (!existsSync(directory)) throw new Error(`The npm package ${name} for ${usedBy} is not installed.`);
      const license = typeof entry.license === "string" ? entry.license : "";
      licenses.addDirectory(name, entry.version ?? "", license || "see files", usedBy, directory);
    });
  }
}

function linkedArchives(map: string, platform: RuntimePlatform): string[] {
  const archives = new Set<string>();
  if (platform === "darwin") {
    for (const match of map.matchAll(/^\[\s*\d+\]\s+(.+?\.a)[([]/gm)) archives.add(match[1] ?? "");
  } else {
    const start = map.indexOf("Archive member included");
    const end = map.search(/^(Discarded input sections|Allocating common symbols|Memory Configuration)/m);
    const section = map.slice(start < 0 ? 0 : start, end < 0 ? undefined : end);
    for (const match of section.matchAll(/^(\S.*?\.(?:a|lib))\(/gm)) archives.add(match[1] ?? "");
  }
  archives.delete("");
  return [...archives].sort();
}

export function linkMapFlag(appleLinker: boolean, mapFile: string): string {
  const path = mapFile.split(sep).join("/");
  return appleLinker ? `-Wl,-map,${path}` : `-Wl,-Map=${path}`;
}

function spdxIdentifiers(expression: string): string[] {
  const ids = expression
    .replace(/[()]/g, " ")
    .split(/\s+(?:AND|OR)\s+|\s+|\//)
    .flatMap((token) => token.split(/\s+WITH\s+/))
    .map((token) => token.trim())
    .filter((token) => token.length > 0 && token !== "AND" && token !== "OR" && token !== "WITH");
  return [...new Set(ids)].sort();
}

function shippedCrates(metadata: CargoMetadata): CargoPackage[] {
  const packages = new Map(metadata.packages.map((item) => [item.id, item]));
  const nodes = new Map((metadata.resolve?.nodes ?? []).map((node) => [node.id, node]));
  const members = new Set(metadata.workspace_members);
  const seen = new Set<string>();
  const queue = [...members];
  while (queue.length > 0) {
    const id = queue.pop() ?? "";
    if (seen.has(id)) continue;
    seen.add(id);
    for (const dependency of nodes.get(id)?.deps ?? []) {
      const item = packages.get(dependency.pkg);
      const bundledSource = item?.name.endsWith("-src") && dependency.dep_kinds.some((kind) => kind.kind === "build");
      if (!bundledSource && !dependency.dep_kinds.some((kind) => kind.kind === null)) continue;
      if (item?.targets.every((target) => target.kind.includes("proc-macro"))) continue;
      queue.push(dependency.pkg);
    }
  }
  return [...seen]
    .filter((id) => !members.has(id))
    .map((id) => packages.get(id))
    .filter((item): item is CargoPackage => item !== undefined)
    .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
}

function licenseFiles(directory: string, depth: number): { path: string; name: string }[] {
  if (!existsSync(directory)) return [];
  const found: { path: string; name: string }[] = [];
  const visit = (folder: string, level: number) => {
    let entries: string[];
    try {
      entries = readdirSync(folder).sort();
    } catch {
      return;
    }
    for (const entry of entries) {
      const path = join(folder, entry);
      let stats: ReturnType<typeof statSync>;
      try {
        stats = statSync(path);
      } catch {
        continue;
      }
      if (stats.isDirectory()) {
        if (level < depth && !SKIPPED_DIRECTORIES.has(entry.toLowerCase())) visit(path, level + 1);
        continue;
      }
      if (!stats.isFile() || stats.size === 0 || !LICENSE_FILE.test(entry)) continue;
      if (/\.(c|h|cc|cpp|rs|js|ts|py|sh|go|pm|pl|in|cmake)$/i.test(entry)) continue;
      const name = relative(directory, path).split(sep).join("__");
      found.push({ path, name });
    }
  };
  visit(directory, 0);
  return found;
}

function uniqueSources(paths: string[]): { path: string; name: string }[] {
  const sources: { path: string; name: string }[] = [];
  for (const path of paths) {
    const parts = path.split(/[\\/]/);
    const name = parts.slice(-2).join("__");
    if (!sources.some((item) => item.name === name)) sources.push({ path, name });
  }
  return sources;
}

function pacmanField(owner: string, field: string): string {
  const info = execFileSync("pacman", ["-Qi", owner], { encoding: "utf8" });
  const line = info.split("\n").find((item) => item.startsWith(field));
  return (line?.split(":").slice(1).join(":") ?? "").replace(/spdx:/g, "").trim();
}

function homebrewKeg(path: string): { name: string; version: string; root: string } | null {
  const match = /^(.*[\\/]Cellar[\\/]([^\\/]+)[\\/]([^\\/]+))[\\/]/.exec(path);
  if (!match?.[1] || !match[2] || !match[3]) return null;
  return { root: match[1], name: match[2], version: match[3] };
}

function isToolchainRuntime(path: string, platform: RuntimePlatform): boolean {
  if (/[\\/]lib[\\/]gcc[\\/]/.test(path))
    return /[\\/](libgcc|libgcc_eh|libstdc\+\+|libsupc\+\+|libatomic)\.a$/.test(path);
  if (platform === "linux") return /[\\/](libc_nonshared|libpthread_nonshared|libmvec_nonshared)\.a$/.test(path);
  if (platform === "darwin") return /[\\/]libclang_rt\.[^\\/]+\.a$/.test(path);
  return false;
}

function normalize(path: string): string {
  const absolute = resolve(path);
  return (existsSync(absolute) ? realpathSync(absolute) : absolute).replace(/\\/g, "/").toLowerCase();
}

function safeName(name: string): string {
  return name.replace(/[^A-Za-z0-9._+-]+/g, "_");
}

function compareEntries(a: PendingLicense, b: PendingLicense): number {
  return (
    a.usedBy.localeCompare(b.usedBy) || a.component.localeCompare(b.component) || a.version.localeCompare(b.version)
  );
}

const cargoPackageSchema = z.object({
  id: z.string(),
  name: z.string(),
  version: z.string(),
  license: z.string().nullable(),
  license_file: z.string().nullable(),
  manifest_path: z.string(),
  targets: z.array(z.object({ kind: z.array(z.string()) })),
});

type CargoPackage = z.infer<typeof cargoPackageSchema>;

const cargoMetadataSchema = z.object({
  packages: z.array(cargoPackageSchema),
  workspace_members: z.array(z.string()),
  resolve: z
    .object({
      nodes: z.array(
        z.object({
          id: z.string(),
          deps: z.array(z.object({ pkg: z.string(), dep_kinds: z.array(z.object({ kind: z.string().nullable() })) })),
        }),
      ),
    })
    .nullable()
    .optional(),
});

type CargoMetadata = z.infer<typeof cargoMetadataSchema>;

const npmLockSchema = z.object({
  packages: z
    .record(
      z.string(),
      z.object({
        version: z.string().optional(),
        license: z.unknown().optional(),
        dev: z.boolean().optional(),
        devOptional: z.boolean().optional(),
        optional: z.boolean().optional(),
      }),
    )
    .optional(),
});

const licenseIndexSchema = z.object({
  target: z.string(),
  components: z.array(
    z.object({
      component: z.string(),
      version: z.string(),
      license: z.string(),
      usedBy: z.string(),
      files: z.array(z.string()),
    }),
  ),
});
