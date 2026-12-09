import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream, existsSync, readFileSync } from "node:fs";
import { mkdir, rename, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { CACHE, REPO } from "./paths";

interface ElectronPackage {
  version: string;
}

const EXECUTABLE: Partial<Record<NodeJS.Platform, string>> = {
  darwin: join("Electron.app", "Contents", "MacOS", "Electron"),
  linux: "electron",
  win32: "electron.exe",
};

function electronVersion(): string {
  const text = readFileSync(join(REPO, "node_modules", "electron", "package.json"), "utf8");
  const parsed: ElectronPackage = JSON.parse(text);
  return parsed.version;
}

function expectedChecksum(zipName: string): string {
  const text = readFileSync(join(REPO, "node_modules", "electron", "checksums.json"), "utf8");
  const sums: Map<string, string> = new Map(Object.entries(JSON.parse(text)));
  const sum = sums.get(zipName);
  if (!sum) throw new Error(`node_modules/electron/checksums.json has no checksum for ${zipName}.`);
  return sum;
}

async function sha256(path: string): Promise<string> {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest("hex");
}

async function download(url: string, target: string): Promise<void> {
  const response = await fetch(url, { redirect: "follow" });
  if (!response.ok || !response.body) throw new Error(`Electron download failed: HTTP ${response.status} for ${url}`);
  const partial = `${target}.part`;
  await writeFile(partial, Buffer.from(await response.arrayBuffer()));
  await rename(partial, target);
}

function extract(zip: string, folder: string): void {
  const command =
    process.platform === "darwin"
      ? { file: "ditto", args: ["-x", "-k", zip, folder] }
      : process.platform === "win32"
        ? { file: "tar", args: ["-xf", zip, "-C", folder] }
        : { file: "unzip", args: ["-q", zip, "-d", folder] };
  const result = spawnSync(command.file, command.args, { stdio: "inherit" });
  if (result.status !== 0) throw new Error(`Could not extract ${zip} (${command.file} exited ${result.status}).`);
}

export async function ensureElectron(): Promise<string> {
  const override = process.env.CODEBOT_E2E_ELECTRON?.trim();
  if (override) return override;
  const relative = EXECUTABLE[process.platform];
  if (!relative) throw new Error(`No Electron executable layout for ${process.platform}.`);
  const version = electronVersion();
  const zipName = `electron-v${version}-${process.platform}-${process.arch}.zip`;
  const folder = join(CACHE, zipName.replace(/\.zip$/u, ""));
  const marker = join(folder, ".verified-sha256");
  const executable = join(folder, relative);
  const checksum = expectedChecksum(zipName);
  if (existsSync(marker) && readFileSync(marker, "utf8").trim() === checksum && existsSync(executable))
    return executable;
  const zip = join(CACHE, "downloads", zipName);
  await mkdir(join(CACHE, "downloads"), { recursive: true });
  if (!existsSync(zip) || (await sha256(zip)) !== checksum) {
    process.stdout.write(`e2e: downloading ${zipName}\n`);
    await download(`https://github.com/electron/electron/releases/download/v${version}/${zipName}`, zip);
  }
  const actual = await sha256(zip);
  if (actual !== checksum) {
    await rm(zip, { force: true });
    throw new Error(`${zipName} has sha256 ${actual}, expected ${checksum}.`);
  }
  await rm(folder, { recursive: true, force: true });
  await mkdir(folder, { recursive: true });
  extract(zip, folder);
  if (!existsSync(executable)) throw new Error(`The Electron archive has no ${relative}.`);
  await writeFile(marker, `${checksum}\n`);
  return executable;
}
