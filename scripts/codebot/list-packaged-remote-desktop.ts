import { spawnSync } from "node:child_process";
import { appendFile, mkdir, readdir, stat, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { createCodeBotLogger } from "@codebot/logging";
import { loadNativeRuntimeLock } from "../native-runtime-lock";
import { verifyThirdPartyLicenses } from "../remote-desktop-runtime-licenses";
import { runtimeTarget, runtimeTargetParts } from "../remote-desktop-runtime-release";
import { remoteDesktopSourceFiles } from "../remote-desktop-runtime-sources";

const logger = createCodeBotLogger("list-packaged-remote-desktop");

type PackagePlatform = "darwin" | "win32" | "linux";

interface PackagedFile {
  path: string;
  bytes: number;
}

const platform = packagePlatform(process.argv[2]);
const architecture = process.argv[3] ?? process.arch;
const outputPath = resolve(process.argv[4] ?? `dist/remote-desktop-files-${platform}-${architecture}.txt`);
const resourcesPath = resolve(unpackedResources(platform, architecture));
const runtimeRoot = join(resourcesPath, "remote-desktop-runtime");
const lock = await loadNativeRuntimeLock();
const target = runtimeTarget(platform, architecture);
const { platform: targetPlatform, architecture: targetArchitecture } = runtimeTargetParts(target);
const binaryRoot = join(runtimeRoot, targetPlatform, targetArchitecture);

const required = [
  ...lock.remoteDesktop.targets[target].map((name) => join(binaryRoot, name)),
  join(binaryRoot, "static/stream.html"),
  join(binaryRoot, "SHA256SUMS.txt"),
  join(runtimeRoot, "source-manifest.json"),
  join(runtimeRoot, "DISTRIBUTION-SHA256SUMS.txt"),
  join(runtimeRoot, "licenses/Sunshine-GPL-3.0.txt"),
  join(runtimeRoot, "licenses/moonlight-web-stream-GPL-3.0.txt"),
  ...(await remoteDesktopSourceFiles(runtimeRoot, lock)).map((name) => join(runtimeRoot, name)),
];
const missing: string[] = [];
for (const path of required) {
  if (!(await isFile(path))) missing.push(path.slice(resourcesPath.length + 1));
}

missing.push(
  ...verifyThirdPartyLicenses(runtimeRoot, target, targetPlatform).map((item) => `remote-desktop-runtime: ${item}`),
);

const files = await listFiles(runtimeRoot);
const totalBytes = files.reduce((sum, file) => sum + file.bytes, 0);
const signatures = platform === "darwin" ? macSignatures(binaryRoot, lock.remoteDesktop.targets[target]) : [];
const lines = [
  `Remote desktop files in the ${platform}-${architecture} package (${files.length} files, ${megabytes(totalBytes)} MB)`,
  `Resources folder: ${resourcesPath}`,
  "",
  ...files.map((file) => `${String(file.bytes).padStart(12)}  remote-desktop-runtime/${file.path}`),
  ...(signatures.length > 0 ? ["", "Code signatures:", ...signatures] : []),
  "",
  missing.length === 0 ? "All required remote desktop files are present." : `Missing: ${missing.join(", ")}`,
];
const text = `${lines.join("\n")}\n`;
await mkdir(resolve(outputPath, ".."), { recursive: true });
await writeFile(outputPath, text);
if (process.env.GITHUB_STEP_SUMMARY) {
  await appendFile(
    process.env.GITHUB_STEP_SUMMARY,
    `### Remote desktop files (${platform}-${architecture})\n\n\`\`\`\n${text}\`\`\`\n`,
  );
}
process.stdout.write(text);
if (missing.length > 0)
  throw new Error(`The package does not contain the remote desktop runtime: ${missing.join(", ")}`);
logger.info(`Listed ${files.length} remote desktop files in ${outputPath}`);

function packagePlatform(value: string | undefined): PackagePlatform {
  const name = value ?? process.platform;
  if (name === "darwin" || name === "win32" || name === "linux") return name;
  throw new Error(`Unsupported package platform: ${name}`);
}

function unpackedResources(name: PackagePlatform, arch: string): string {
  if (name === "darwin") return `dist/${arch === "arm64" ? "mac-arm64" : "mac"}/OpenBot Code.app/Contents/Resources`;
  if (name === "win32") return "dist/win-unpacked/resources";
  return arch === "arm64" ? "dist/linux-arm64-unpacked/resources" : "dist/linux-unpacked/resources";
}

async function isFile(path: string): Promise<boolean> {
  try {
    return (await stat(path)).isFile();
  } catch {
    return false;
  }
}

async function listFiles(root: string, prefix = ""): Promise<PackagedFile[]> {
  const entries = await readdir(join(root, prefix), { withFileTypes: true }).catch(() => []);
  const found: PackagedFile[] = [];
  for (const entry of entries.sort((left, right) => left.name.localeCompare(right.name))) {
    const path = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) found.push(...(await listFiles(root, path)));
    else found.push({ path, bytes: (await stat(join(root, path))).size });
  }
  return found;
}

function macSignatures(root: string, names: readonly string[]): string[] {
  return names.map((name) => {
    const path = join(root, name.startsWith("Sunshine.app/") ? "Sunshine.app" : name);
    const verify = spawnSync("codesign", ["--verify", "--strict", "--deep", path], { encoding: "utf8" });
    const details = spawnSync("codesign", ["-dvv", path], { encoding: "utf8" });
    const description = `${details.stdout}${details.stderr}`;
    const authority = /^Authority=(.+)$/mu.exec(description)?.[1] ?? "ad hoc";
    const flags = /flags=(0x[0-9a-f]+\([^)]*\))/u.exec(description)?.[1] ?? "none";
    const valid = verify.status === 0 ? "valid" : `invalid: ${verify.stderr.trim()}`;
    return `${name}: ${valid}; authority ${authority}; flags ${flags}`;
  });
}

function megabytes(bytes: number): string {
  return (bytes / 1_048_576).toFixed(1);
}
