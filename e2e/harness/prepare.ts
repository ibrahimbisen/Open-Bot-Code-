import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { buildMainAndPreload } from "./app-build";
import { APP_OUT, REPO } from "./paths";
import {
  APP_BINARIES,
  binaryOverrides,
  type CargoBuild,
  cargoBuild,
  type StagedBinary,
  stageBinaries,
} from "./rust-bins";
import type { RunManifest } from "./session";

export interface RunPlan {
  runId: string;
  electron: string;
  profiles: string[];
  buildRust: boolean;
  buildApp: boolean;
}

export interface RunManifestFile extends RunManifest {
  binaries: StagedBinary[];
  rustBuild: CargoBuild | null;
  appBuild: { builtAt: string; ms: number };
  profiles: string[];
  gitHead: string;
  dirtyFiles: number;
}

export function planPath(runDir: string): string {
  return join(runDir, "plan.json");
}

export function manifestPath(runDir: string): string {
  return join(runDir, "manifest.json");
}

export async function prepareRun(plan: RunPlan, runDir: string, say: (message: string) => void): Promise<void> {
  let rustBuild: RunManifestFile["rustBuild"] = null;
  if (plan.buildRust) {
    say("cargo build (debug) of the app sidecars ...");
    const build = cargoBuild(APP_BINARIES);
    say(
      `cargo build ${build.ok ? "ok" : "FAILED (using the last built binaries)"} in ${Math.round(build.ms / 1000)} s`,
    );
    for (const crate of build.crates)
      say(`  ${crate.crate}: ${crate.ok ? "ok" : `FAILED, last built binary kept (${crate.error})`}`);
    rustBuild = build;
  }
  const earlier = manifestPath(runDir);
  const reuseStaged = !plan.buildRust && existsSync(earlier);
  const staged: StagedBinary[] = reuseStaged
    ? JSON.parse(readFileSync(earlier, "utf8")).binaries
    : stageBinaries(APP_BINARIES, join(runDir, "bin"));
  if (reuseStaged) say("reusing the binaries staged earlier in this run folder");
  for (const binary of staged) say(`binary ${binary.name}: ${binary.path ? `built ${binary.builtAt}` : "MISSING"}`);

  const previousStamp = join(APP_OUT, "e2e-build.json");
  let appBuild: RunManifestFile["appBuild"];
  if (!plan.buildApp && existsSync(previousStamp)) {
    say("reusing the last build of main and preload");
    appBuild = JSON.parse(readFileSync(previousStamp, "utf8"));
  } else {
    say("electron-vite build of main and preload ...");
    appBuild = await buildMainAndPreload();
    say(`main and preload built in ${appBuild.ms} ms`);
  }
  writeFileSync(join(runDir, "app-build.json"), `${JSON.stringify(appBuild, null, 2)}\n`);

  const manifest: RunManifestFile = {
    runId: plan.runId,
    electron: plan.electron,
    binaryOverrides: binaryOverrides(staged),
    binaries: staged,
    rustBuild,
    appBuild,
    profiles: plan.profiles,
    gitHead: spawnSync("git", ["rev-parse", "HEAD"], { cwd: REPO, encoding: "utf8" }).stdout.trim(),
    dirtyFiles: spawnSync("git", ["status", "--porcelain"], { cwd: REPO, encoding: "utf8" })
      .stdout.split("\n")
      .filter(Boolean).length,
  };
  writeFileSync(earlier, `${JSON.stringify(manifest, null, 2)}\n`);
}
