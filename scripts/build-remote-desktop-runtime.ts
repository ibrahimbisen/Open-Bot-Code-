import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { accessSync, copyFileSync, mkdirSync, realpathSync } from "node:fs";
import { cp, mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import {
  type BundledLibrary,
  bundledLibraryLicense,
  bundledLibraryLicenses,
  bundleMacDynamicLibraries,
} from "./mac-runtime-dylibs";
import { createRemoteDesktopSourceManifest, loadNativeRuntimeLock } from "./native-runtime-lock";
import {
  collectCargoLicenses,
  collectNpmLicenses,
  linkMapFlag,
  ThirdPartyLicenses,
  verifyThirdPartyLicenses,
} from "./remote-desktop-runtime-licenses";
import { runtimeTarget, runtimeTargetParts } from "./remote-desktop-runtime-release";
import { BUILD_DEPS_SOURCES, buildDepsSourceFile } from "./remote-desktop-runtime-sources";

const platform =
  process.platform === "darwin" || process.platform === "win32" || process.platform === "linux"
    ? process.platform
    : null;
if (!platform) throw new Error("The remote desktop runtime supports macOS, Windows and Linux only.");
const architecture = process.arch === "arm64" ? "arm64" : process.arch === "x64" ? "x64" : null;
if (!architecture || (platform === "win32" && architecture !== "x64")) {
  throw new Error(`Unsupported remote desktop target: ${process.platform}-${process.arch}.`);
}
const tarExecutable =
  process.platform === "win32" ? join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe") : "tar";

const LINUX_SUNSHINE_OPTIONS = [
  "-DBOOST_LOCALE_ENABLE_ICU=OFF",
  "-DCMAKE_BUILD_WITH_INSTALL_RPATH=ON",
  "-DCMAKE_INSTALL_RPATH=$ORIGIN/lib",
  "-DSUNSHINE_ENABLE_CUDA=OFF",
  "-DSUNSHINE_ENABLE_DRM=OFF",
  "-DSUNSHINE_ENABLE_KWIN=OFF",
  "-DSUNSHINE_ENABLE_PORTAL=OFF",
  "-DSUNSHINE_ENABLE_TRAY=OFF",
  "-DSUNSHINE_ENABLE_VAAPI=OFF",
  "-DSUNSHINE_ENABLE_VULKAN=OFF",
  "-DSUNSHINE_ENABLE_WAYLAND=OFF",
  "-DSUNSHINE_ENABLE_X11=ON",
];

const SUNSHINE_LINK_MAP = "sunshine-link.map";
const SUNSHINE_LINK_MAP_COPY = "sunshine-link-final.map";

const LINUX_BUNDLED_LIBRARIES: Readonly<Record<string, string>> = {
  "libminiupnpc.so.17": "libminiupnpc17",
};

const lock = await loadNativeRuntimeLock();
const outputRoot = resolve("build/remote-desktop-runtime", platform, architecture);
const workRoot = await mkdtemp(join(tmpdir(), "codebot-remote-desktop-build-"));

try {
  const sunshineSource = await downloadAndExtract(
    lock.remoteDesktop.sunshine.sourceArchive,
    lock.remoteDesktop.sunshine.sourceSha256,
    join(workRoot, "sunshine"),
  );
  const moonlightSource = await downloadAndExtract(
    lock.remoteDesktop.moonlightWeb.sourceArchive,
    lock.remoteDesktop.moonlightWeb.sourceSha256,
    join(workRoot, "moonlight"),
  );
  await preparePinnedCheckout(sunshineSource, lock.remoteDesktop.sunshine, requiredSunshineSubmodules(platform));
  await preparePinnedCheckout(moonlightSource, lock.remoteDesktop.moonlightWeb);
  await prepareCodeBotSource(sunshineSource, lock.remoteDesktop.sunshine);
  await prepareCodeBotSource(moonlightSource, lock.remoteDesktop.moonlightWeb);
  auditNpmDependencies(sunshineSource);
  auditNpmDependencies(moonlightSource);

  await rm(outputRoot, { recursive: true, force: true });
  await mkdir(outputRoot, { recursive: true });
  await packageCorrespondingSource(sunshineSource, moonlightSource, lock);
  buildSunshine(sunshineSource, lock.remoteDesktop.sunshine.version, lock.remoteDesktop.sunshine.commit);
  buildMoonlight(moonlightSource);

  const sunshineBinary = findSunshineBinary(sunshineSource);
  const executableSuffix = platform === "win32" ? ".exe" : "";
  if (platform === "darwin") {
    await cp(join(sunshineSource, "build-codebot", "Sunshine.app"), join(outputRoot, "Sunshine.app"), {
      recursive: true,
    });
  } else {
    await cp(sunshineBinary, join(outputRoot, `sunshine${executableSuffix}`));
  }
  if (platform === "win32") {
    await cp(join(sunshineSource, "src_assets/windows/assets/shaders"), join(outputRoot, "assets/shaders"), {
      recursive: true,
    });
  }
  await cp(
    join(moonlightSource, "target/release", `web-server${executableSuffix}`),
    join(outputRoot, `web-server${executableSuffix}`),
  );
  await cp(
    join(moonlightSource, "target/release", `streamer${executableSuffix}`),
    join(outputRoot, `streamer${executableSuffix}`),
  );
  await cp(join(moonlightSource, "dist"), join(outputRoot, "static"), { recursive: true });
  let bundledLibraries: BundledLibrary[] = [];
  if (platform === "darwin") {
    const bundled = bundleMacRuntimeDependencies(outputRoot);
    bundledLibraries = bundled.libraries;
    signMacRuntime(outputRoot, bundled.signTargets);
  }
  if (platform === "linux") bundledLibraries = bundleLinuxRuntimeDependencies(outputRoot);

  const licenses = resolve("build/remote-desktop-runtime/licenses");
  await mkdir(licenses, { recursive: true });
  await Promise.all([
    cp(join(sunshineSource, "LICENSE"), join(licenses, "Sunshine-GPL-3.0.txt")),
    cp(join(moonlightSource, "LICENSE"), join(licenses, "moonlight-web-stream-GPL-3.0.txt")),
    ...(platform === "linux" ? linuxLibraryLicenses(bundledLibraries) : bundledLibraryLicenses(bundledLibraries)).map(
      ({ file, source }) => cp(source, join(licenses, file)),
    ),
    writeFile(
      resolve("build/remote-desktop-runtime/source-manifest.json"),
      `${JSON.stringify(createRemoteDesktopSourceManifest(lock), null, 2)}\n`,
    ),
  ]);
  await writeThirdPartyLicenses(sunshineSource, moonlightSource, licenses, lock);
  await writeChecksums(outputRoot);
  await writeChecksums(resolve("build/remote-desktop-runtime"), "DISTRIBUTION-SHA256SUMS.txt");
  console.log(`Built the pinned Sunshine and Moonlight Web runtime in ${outputRoot}`);
} finally {
  await rm(workRoot, { recursive: true, force: true });
}

async function packageCorrespondingSource(
  sunshineSource: string,
  moonlightSource: string,
  lock: Awaited<ReturnType<typeof loadNativeRuntimeLock>>,
): Promise<void> {
  const sourceOutput = resolve("build/remote-desktop-runtime/sources");
  await rm(sourceOutput, { recursive: true, force: true });
  await mkdir(sourceOutput, { recursive: true });
  const exclusions = [
    "--exclude=.git",
    "--exclude=node_modules",
    "--exclude=target",
    "--exclude=dist",
    "--exclude=build-codebot",
  ];
  execFileSync(
    tarExecutable,
    [
      "-czf",
      join(sourceOutput, `Sunshine-${lock.remoteDesktop.sunshine.version}-source.tar.gz`),
      ...exclusions,
      "-C",
      sunshineSource,
      ".",
    ],
    { stdio: "inherit" },
  );
  execFileSync(
    tarExecutable,
    [
      "-czf",
      join(sourceOutput, `moonlight-web-stream-${lock.remoteDesktop.moonlightWeb.version}-codebot-source.tar.gz`),
      ...exclusions,
      "-C",
      moonlightSource,
      ".",
    ],
    { stdio: "inherit" },
  );
  await cp(
    resolve(lock.remoteDesktop.sunshine.patch.path),
    join(sourceOutput, lock.remoteDesktop.sunshine.patch.path.split("/").at(-1) ?? "sunshine-codebot.patch"),
  );
  await cp(
    resolve(lock.remoteDesktop.moonlightWeb.patch.path),
    join(sourceOutput, lock.remoteDesktop.moonlightWeb.patch.path.split("/").at(-1) ?? "moonlight-codebot.patch"),
  );
  await packageBuildDepsSources(sunshineSource, sourceOutput);
  await writeFile(
    join(sourceOutput, "README.txt"),
    [
      "These archives are the corresponding source used to build the bundled GPL-3.0 Sunshine and Moonlight Web programs. Both archives already contain the CodeBot changes. The separate patches show those changes against the pinned upstream versions.",
      `Sunshine links FFmpeg, x264 and x265 from the LizardByte build-deps release that its third-party/build-deps submodule pins. The build scripts and patches of that release are in the Sunshine archive under third-party/build-deps. ${BUILD_DEPS_SOURCES.map((item) => `${buildDepsSourceFile(item)} is ${item.name} at commit ${item.commit} (https://github.com/${item.repository}).`).join(" ")}`,
      "",
    ].join("\n"),
  );
}

async function packageBuildDepsSources(sunshineSource: string, sourceOutput: string): Promise<void> {
  const buildDeps = join(sunshineSource, "third-party", "build-deps");
  for (const item of BUILD_DEPS_SOURCES) {
    const pinned = execFileSync("git", ["-C", buildDeps, "ls-tree", "HEAD", item.submodule], { encoding: "utf8" })
      .trim()
      .split(/\s+/)[2];
    if (pinned !== item.commit) {
      throw new Error(`build-deps pins ${item.submodule} at ${pinned ?? "nothing"}, not ${item.commit}.`);
    }
    const url = `https://github.com/${item.repository}/archive/${item.commit}.tar.gz`;
    const response = await fetch(url);
    if (!response.ok) throw new Error(`The ${item.name} source download failed with HTTP ${response.status}.`);
    const bytes = Buffer.from(await response.arrayBuffer());
    if (sha256(bytes) !== item.sha256) throw new Error(`The ${item.name} source checksum failed for ${url}.`);
    await writeFile(join(sourceOutput, buildDepsSourceFile(item)), bytes);
  }
}

async function downloadAndExtract(url: string, expectedSha256: string, destination: string): Promise<string> {
  const archive = `${destination}.tar.gz`;
  const response = await fetch(url);
  if (!response.ok) throw new Error(`Runtime source download failed with HTTP ${response.status}.`);
  const bytes = Buffer.from(await response.arrayBuffer());
  if (sha256(bytes) !== expectedSha256) throw new Error(`Runtime source checksum failed for ${url}.`);
  await writeFile(archive, bytes);
  await mkdir(destination, { recursive: true });
  execFileSync(tarExecutable, ["-xzf", archive, "--strip-components=1", "-C", destination], { stdio: "inherit" });
  return destination;
}

async function preparePinnedCheckout(
  source: string,
  runtime: { repository: string; commit: string; licenseSha256: string; submodules: Record<string, string> },
  requiredSubmodules: string[] = Object.keys(runtime.submodules),
): Promise<void> {
  if (sha256(await readFile(join(source, "LICENSE"))) !== runtime.licenseSha256) {
    throw new Error(`Runtime license checksum failed for ${runtime.repository}.`);
  }
  await rm(source, { recursive: true, force: true });
  execFileSync("git", ["clone", "--quiet", "--filter=blob:none", "--no-checkout", runtime.repository, source]);
  execFileSync("git", ["fetch", "--quiet", "--depth", "1", "origin", runtime.commit], { cwd: source });
  execFileSync("git", ["checkout", "--quiet", "--detach", "FETCH_HEAD"], { cwd: source });
  if (requiredSubmodules.length === 0) return;
  const rootSubmodules = requiredSubmodules.filter(
    (path) => !requiredSubmodules.some((candidate) => candidate !== path && path.startsWith(`${candidate}/`)),
  );
  execFileSync("git", ["submodule", "update", "--init", ...rootSubmodules], { cwd: source, stdio: "inherit" });
  for (const root of rootSubmodules) {
    const nested = requiredSubmodules
      .filter((path) => path.startsWith(`${root}/`))
      .map((path) => path.slice(root.length + 1));
    if (nested.length > 0) {
      execFileSync("git", ["submodule", "update", "--init", ...nested], { cwd: join(source, root), stdio: "inherit" });
    }
  }
  for (const path of requiredSubmodules) {
    const expectedCommit = runtime.submodules[path];
    if (!expectedCommit) throw new Error(`The required submodule is not pinned: ${path}.`);
    const actualCommit = execFileSync("git", ["-C", join(source, path), "rev-parse", "HEAD"], {
      encoding: "utf8",
    }).trim();
    if (actualCommit !== expectedCommit) throw new Error(`Unexpected submodule commit for ${path}.`);
  }
}

function requiredSunshineSubmodules(targetPlatform: "darwin" | "win32" | "linux"): string[] {
  const common = [
    "third-party/Simple-Web-Server",
    "third-party/build-deps",
    "third-party/googletest",
    "third-party/libdisplaydevice",
    "third-party/moonlight-common-c",
    "third-party/moonlight-common-c/enet",
    "third-party/moonlight-common-c/nanors/deps/simde",
    "third-party/nanors",
    "third-party/nv-codec-headers",
    "third-party/tray",
  ];
  if (targetPlatform === "darwin") return [...common, "third-party/TPCircularBuffer"];
  if (targetPlatform === "linux") return [...common, "third-party/glad", "third-party/inputtino"];
  return [...common, "third-party/ViGEmClient", "third-party/glad", "third-party/nvapi"];
}

function buildSunshine(source: string, version: string, commit: string): void {
  const build = join(source, "build-codebot");
  const generator = process.env.CMAKE_GENERATOR ?? (hasExecutable("ninja") ? "Ninja" : "Unix Makefiles");
  const buildEnvironment = {
    ...process.env,
    BRANCH: "master",
    BUILD_VERSION: version,
    COMMIT: commit,
    TAG: version,
  };
  execFileSync(
    "cmake",
    [
      "-S",
      source,
      "-B",
      build,
      "-G",
      generator,
      "-DCMAKE_BUILD_TYPE=Release",
      "-DBUILD_DOCS=OFF",
      "-DBUILD_TESTS=ON",
      "-DCODEBOT_SECURITY_TESTS=ON",
      "-DBUILD_WERROR=OFF",
      `-DCMAKE_EXE_LINKER_FLAGS=${linkMapFlag(platform === "darwin", join(build, SUNSHINE_LINK_MAP))}`,
      ...(platform === "linux" ? LINUX_SUNSHINE_OPTIONS : []),
    ],
    { env: buildEnvironment, stdio: "inherit" },
  );
  execFileSync("cmake", ["--build", build, "--config", "Release", "--parallel", "--target", "web-ui"], {
    stdio: "inherit",
  });
  execFileSync("cmake", ["--build", build, "--config", "Release", "--parallel", "--target", "sunshine"], {
    stdio: "inherit",
  });
  copyFileSync(join(build, SUNSHINE_LINK_MAP), join(build, SUNSHINE_LINK_MAP_COPY));
  execFileSync("cmake", ["--build", build, "--config", "Release", "--parallel", "--target", "test_sunshine"], {
    stdio: "inherit",
  });
  const securityTests = join(build, "tests", platform === "win32" ? "test_sunshine.exe" : "test_sunshine");
  execFileSync(
    securityTests,
    [
      "--gtest_filter=InputPacketValidationTest.*:ControlPacketTests.*:CryptoTest.*:ClientAuthorizationTest.*:PairingSessionRegistryTest.*:ConfigHttpTest.Pairing*:PairingTest.*",
    ],
    {
      cwd: join(build, "tests"),
      stdio: "inherit",
    },
  );
  if (platform === "darwin") {
    execFileSync("cmake", ["--build", build, "--config", "Release", "--target", "codebot-setup-test"], {
      stdio: "inherit",
    });
    execFileSync(join(build, "codebot-setup-test"), [], { stdio: "inherit" });
  }
}

async function writeThirdPartyLicenses(
  sunshineSource: string,
  moonlightSource: string,
  licensesRoot: string,
  lock: Awaited<ReturnType<typeof loadNativeRuntimeLock>>,
): Promise<void> {
  const build = join(sunshineSource, "build-codebot");
  const target = runtimeTarget();
  const { platform: targetPlatform } = runtimeTargetParts(target);
  const licenses = new ThirdPartyLicenses(targetPlatform, process.cwd());
  licenses.addLinkedArchives(join(build, SUNSHINE_LINK_MAP_COPY), build);
  licenses.addFetchedSources(build);
  licenses.addSunshineSubmodules(
    sunshineSource,
    lock.remoteDesktop.sunshine.submodules,
    requiredSunshineSubmodules(targetPlatform),
  );
  licenses.addFfmpegHeaders();
  if (platform === "darwin") collectNpmLicenses(licenses, sunshineSource, "sunshine");
  collectNpmLicenses(licenses, moonlightSource, "moonlight-web-stream");
  const environment = moonlightCargoEnvironment();
  const host = /^host: (\S+)$/m.exec(
    execFileSync("rustc", ["-vV"], { cwd: moonlightSource, env: environment, encoding: "utf8" }),
  )?.[1];
  if (!host) throw new Error("rustc did not report its host target.");
  collectCargoLicenses(licenses, moonlightSource, host, environment);
  if (licenses.problems.length > 0) {
    throw new Error(`The runtime is missing licences:\n${licenses.problems.join("\n")}`);
  }
  await rm(join(licensesRoot, "third-party"), { recursive: true, force: true });
  const index = await licenses.write(licensesRoot, target);
  const problems = verifyThirdPartyLicenses(dirname(licensesRoot), target, targetPlatform);
  if (problems.length > 0) throw new Error(`The runtime is missing licences: ${problems.join("; ")}`);
  console.log(`Wrote the licences of ${index.components.length} third-party components.`);
}

function buildMoonlight(source: string): void {
  execFileSync("npm", ["ci"], { cwd: source, stdio: "inherit" });
  execFileSync("npm", ["run", "build"], { cwd: source, stdio: "inherit" });
  execFileSync("cargo", ["build", "--locked", "--release"], {
    cwd: source,
    env: moonlightCargoEnvironment(),
    stdio: "inherit",
  });
}

function moonlightCargoEnvironment(): NodeJS.ProcessEnv {
  if (platform !== "darwin" || architecture !== "x64") return process.env;
  const resourceDirectory = execFileSync("xcrun", ["clang", "-print-resource-dir"], { encoding: "utf8" }).trim();
  const runtimeLibrary = join(resourceDirectory, "lib", "darwin", "libclang_rt.osx.a");
  accessSync(runtimeLibrary);
  const variable = "CARGO_TARGET_X86_64_APPLE_DARWIN_RUSTFLAGS";
  const flags = [process.env[variable], `-C link-arg=${runtimeLibrary}`].filter(Boolean).join(" ");
  return { ...process.env, [variable]: flags };
}

async function applyCodeBotPatch(source: string, entry: { path: string; sha256: string }): Promise<void> {
  const patch = resolve(entry.path);
  if (sha256(await readFile(patch)) !== entry.sha256) {
    throw new Error(`Runtime patch checksum failed for ${entry.path}.`);
  }
  execFileSync("git", ["apply", "--check", patch], { cwd: source, stdio: "inherit" });
  execFileSync("git", ["apply", patch], { cwd: source, stdio: "inherit" });
}

async function prepareCodeBotSource(
  source: string,
  runtime: Awaited<ReturnType<typeof loadNativeRuntimeLock>>["remoteDesktop"]["sunshine"],
): Promise<void> {
  if (runtime.sourceMode === "upstream-with-patch") {
    await applyCodeBotPatch(source, runtime.patch);
    await applyRuntimeOverrides(source, runtime.overrides);
    return;
  }

  if (runtime.overrides.length > 0) {
    throw new Error(`The CodeBot fork must include its overrides: ${runtime.repository}.`);
  }
}

async function applyRuntimeOverrides(
  sourceRoot: string,
  entries: Array<{ source: string; destination: string; sha256: string }>,
): Promise<void> {
  for (const entry of entries) {
    const source = resolve(entry.source);
    if (sha256(await readFile(source)) !== entry.sha256) {
      throw new Error(`Runtime override checksum failed for ${entry.source}.`);
    }
    const destination = join(sourceRoot, ...entry.destination.split("/"));
    await mkdir(dirname(destination), { recursive: true });
    await cp(source, destination);
  }
}

function auditNpmDependencies(source: string): void {
  execFileSync("npm", ["audit", "--audit-level=high"], { cwd: source, stdio: "inherit" });
}

function bundleMacRuntimeDependencies(root: string): { libraries: BundledLibrary[]; signTargets: string[] } {
  const app = join(root, "Sunshine.app", "Contents");
  const inBundle = bundleMacDynamicLibraries(join(app, "MacOS", "Sunshine"), join(app, "Frameworks"));
  const besideExecutables = ["web-server", "streamer"].flatMap((executable) =>
    bundleMacDynamicLibraries(join(root, executable), join(root, "lib")),
  );
  return {
    libraries: [...inBundle, ...besideExecutables],
    signTargets: besideExecutables.map((library) => library.path),
  };
}

function bundleLinuxRuntimeDependencies(root: string): BundledLibrary[] {
  const libraries: BundledLibrary[] = [];
  for (const line of execFileSync("ldd", [join(root, "sunshine")], { encoding: "utf8" }).split("\n")) {
    const [, name, load] = /^\s*(\S+) => (\/\S+)/.exec(line) ?? [];
    if (!name || !load || !LINUX_BUNDLED_LIBRARIES[name]) continue;
    const path = join(root, "lib", name);
    const origin = realpathSync(load);
    mkdirSync(dirname(path), { recursive: true });
    copyFileSync(origin, path);
    libraries.push({ name, path, origin });
  }
  const missing = Object.keys(LINUX_BUNDLED_LIBRARIES).filter(
    (name) => !libraries.some((library) => library.name === name),
  );
  if (missing.length > 0) throw new Error(`Sunshine does not load ${missing.join(", ")}, so it cannot be bundled.`);
  return libraries;
}

// Debian keeps the licence of a package in /usr/share/doc/<package>/copyright.
function linuxLibraryLicenses(libraries: readonly BundledLibrary[]): { file: string; source: string }[] {
  return libraries.map((library) => {
    const entry = bundledLibraryLicense(library.name);
    if (!entry) throw new Error(`${library.name} would ship in the runtime with no licence recorded for it.`);
    return { file: entry.license, source: `/usr/share/doc/${LINUX_BUNDLED_LIBRARIES[library.name]}/copyright` };
  });
}

function signMacRuntime(root: string, bundledLibraries: string[] = []): void {
  execFileSync("codesign", ["--force", "--deep", "--sign", "-", join(root, "Sunshine.app")], {
    stdio: "inherit",
  });
  for (const target of [...new Set(bundledLibraries), ...["web-server", "streamer"].map((name) => join(root, name))]) {
    execFileSync("codesign", ["--force", "--sign", "-", target], { stdio: "inherit" });
  }
}

function findSunshineBinary(source: string): string {
  const suffix = platform === "win32" ? ".exe" : "";
  const candidates = [
    join(source, "build-codebot", `sunshine${suffix}`),
    join(source, "build-codebot", "sunshine", `sunshine${suffix}`),
    join(source, "build-codebot", "Release", `sunshine${suffix}`),
    join(source, "build-codebot", "Sunshine.app", "Contents", "MacOS", "Sunshine"),
  ];
  for (const candidate of candidates) {
    try {
      accessSync(candidate);
      return candidate;
    } catch {}
  }
  throw new Error("The Sunshine build did not produce its executable.");
}

function hasExecutable(name: string): boolean {
  try {
    execFileSync(platform === "win32" ? "where" : "which", [name], { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
}

async function writeChecksums(root: string, fileName = "SHA256SUMS.txt"): Promise<void> {
  const names = (await listFiles(root)).filter((name) => name !== fileName);
  const lines = await Promise.all(
    names.map(async (name) => `${sha256(await readFile(join(root, ...name.split("/"))))}  ${name}`),
  );
  await writeFile(join(root, fileName), `${lines.join("\n")}\n`);
}

async function listFiles(root: string, prefix = ""): Promise<string[]> {
  const files: string[] = [];
  for (const entry of await readdir(join(root, ...prefix.split("/").filter(Boolean)), { withFileTypes: true })) {
    const relativePath = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) files.push(...(await listFiles(root, relativePath)));
    else files.push(relativePath);
  }
  return files.sort();
}

function sha256(value: Uint8Array): string {
  return createHash("sha256").update(value).digest("hex");
}
