import { readdir } from "node:fs/promises";
import { basename, join } from "node:path";
import type { NativeRuntimeLock } from "./native-runtime-lock";

export async function remoteDesktopSourceFiles(distributionRoot: string, lock: NativeRuntimeLock): Promise<string[]> {
  const { sunshine, moonlightWeb } = lock.remoteDesktop;
  const moonlightPrefix = `moonlight-web-stream-${moonlightWeb.version}-`;
  const names = await readdir(join(distributionRoot, "sources")).catch(() => []);
  const moonlightSource =
    names.find((name) => name.startsWith(moonlightPrefix) && name.endsWith("-source.tar.gz")) ??
    `${moonlightPrefix}source.tar.gz`;
  return [
    `Sunshine-${sunshine.version}-source.tar.gz`,
    basename(sunshine.patch.path),
    moonlightSource,
    basename(moonlightWeb.patch.path),
  ].map((name) => `sources/${name}`);
}
