import { readdir } from "node:fs/promises";
import { basename, join } from "node:path";
import type { NativeRuntimeLock } from "./native-runtime-lock";

interface BuildDepsSource {
  readonly name: string;
  readonly repository: string;
  readonly submodule: string;
  readonly commit: string;
  readonly sha256: string;
}

export const BUILD_DEPS_SOURCES: readonly BuildDepsSource[] = [
  {
    name: "FFmpeg",
    repository: "FFmpeg/FFmpeg",
    submodule: "third-party/FFmpeg/FFmpeg",
    commit: "fb216b5facde2c97cb0ce2e75fb3228aa5ac21fa",
    sha256: "d19480a58f86ced6913c41f1f6fed69ef45383529d1f348541344f301ae67165",
  },
  {
    name: "x264",
    repository: "LizardByte-infrastructure/x264",
    submodule: "third-party/FFmpeg/x264",
    commit: "b35605ace3ddf7c1a5d67a2eb553f034aef41d55",
    sha256: "cd71a7515b0e9a012e1ac9b1f8415bebcaf6fc97d4db32286642ac4c0fbe24f9",
  },
  {
    name: "x265",
    repository: "LizardByte-infrastructure/x265_git",
    submodule: "third-party/FFmpeg/x265_git",
    commit: "1d117bed4747758b51bd2c124d738527e30392cb",
    sha256: "2fc3a96c2423db101f29b714d3551f1126a35c94dc5f5160633c70d482d1af6d",
  },
];

export function buildDepsSourceFile(source: BuildDepsSource): string {
  return `${source.name}-${source.commit.slice(0, 12)}-source.tar.gz`;
}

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
    ...BUILD_DEPS_SOURCES.map(buildDepsSourceFile),
  ].map((name) => `sources/${name}`);
}
