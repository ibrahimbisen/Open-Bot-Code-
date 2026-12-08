import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdir } from "node:fs/promises";
import { join, resolve } from "node:path";
import { createCodeBotLogger } from "@codebot/logging";
import { WINDOWS_LOCKED_ACCESS_SERVICE_FILE } from "../src/main/remote-desktop-locked-access-scripts";

const logger = createCodeBotLogger("build-remote-desktop-service");

export const REMOTE_DESKTOP_SERVICE_SOURCE = "resources/remote-desktop-service/windows/RemoteDesktopService.cs";

export function remoteDesktopServiceOutput(sourceRoot = process.cwd()): string {
  return resolve(sourceRoot, "build", "remote-desktop-service", "win32", "x64", WINDOWS_LOCKED_ACCESS_SERVICE_FILE);
}

function compiler(): string {
  const windows = process.env.SystemRoot ?? process.env.WINDIR ?? "C:\\Windows";
  const path = join(windows, "Microsoft.NET", "Framework64", "v4.0.30319", "csc.exe");
  if (!existsSync(path)) throw new Error(`The .NET Framework C# compiler is missing: ${path}`);
  return path;
}

export async function buildRemoteDesktopService(sourceRoot = process.cwd()): Promise<string> {
  const output = remoteDesktopServiceOutput(sourceRoot);
  await mkdir(resolve(output, ".."), { recursive: true });
  execFileSync(
    compiler(),
    [
      "/nologo",
      "/target:exe",
      "/platform:x64",
      "/optimize+",
      "/warnaserror+",
      "/reference:System.ServiceProcess.dll",
      `/out:${output}`,
      resolve(sourceRoot, REMOTE_DESKTOP_SERVICE_SOURCE),
    ],
    { stdio: "inherit" },
  );
  return output;
}

if (import.meta.main) {
  if (process.platform !== "win32") {
    logger.info("The locked-screen remote desktop service builds only on Windows.");
  } else {
    logger.info(`Built ${await buildRemoteDesktopService()}`);
  }
}
