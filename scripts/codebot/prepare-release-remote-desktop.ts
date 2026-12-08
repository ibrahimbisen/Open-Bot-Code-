import { appendFile, readFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { isDynamicRecord, isString } from "@codebot/contracts/runtime-values";
import { createCodeBotLogger } from "@codebot/logging";
import { installRemoteDesktopRuntime, installRemoteDesktopRuntimeArchive } from "../install-remote-desktop-runtime";
import {
  createRemoteDesktopInputDigest,
  hasPinnedRemoteDesktopArtifacts,
  loadNativeRuntimeLock,
} from "../native-runtime-lock";
import { runtimeArtifactName, runtimeTarget } from "../remote-desktop-runtime-release";

const logger = createCodeBotLogger("prepare-release-remote-desktop");

const target = runtimeTarget(process.argv[2], process.argv[3]);
const artifactFolder = process.env.CODEBOT_RUNTIME_ARTIFACT_DIR?.trim() || null;
const lock = await loadNativeRuntimeLock();
const outputRoot = resolve("build/remote-desktop-runtime");

async function installFromBuildArtifact(folder: string): Promise<void> {
  const metadata = JSON.parse(await readFile(join(folder, `${target}.json`), "utf8"));
  if (
    !isDynamicRecord(metadata) ||
    metadata.target !== target ||
    !isString(metadata.sha256) ||
    metadata.inputDigest !== createRemoteDesktopInputDigest(lock)
  ) {
    throw new Error(`The ${target} runtime build does not belong to the recipe in native-runtime.lock.json.`);
  }
  const archiveBytes = await readFile(join(folder, runtimeArtifactName(target)));
  await installRemoteDesktopRuntimeArchive({
    archiveBytes,
    expectedSha256: metadata.sha256,
    outputRoot,
    target,
    lock,
  });
}

let source: "release" | "build" | "none";
if (hasPinnedRemoteDesktopArtifacts(lock)) {
  await installRemoteDesktopRuntime({ target });
  source = "release";
} else if (artifactFolder) {
  await installFromBuildArtifact(artifactFolder);
  source = "build";
} else {
  source = "none";
  process.stdout.write(
    "::warning::native-runtime.lock.json pins no remote desktop runtime. This package has no remote desktop.\n",
  );
}
if (process.env.GITHUB_OUTPUT) {
  await appendFile(process.env.GITHUB_OUTPUT, `bundled=${source === "none" ? "false" : "true"}\nsource=${source}\n`);
}
logger.info(`Remote desktop runtime for ${target}: ${source}`);
