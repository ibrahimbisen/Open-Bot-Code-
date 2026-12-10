// Stages the voice runtime for the Tauri bundle, as `extraResources` of electron-builder.yml bundles
// `.codebot-build/voice/runtime` as `voice/runtime` for the Electron app.
//
// Input: the folder that `bun scripts/prepare-voice.ts --runtime-only` makes, `.codebot-build/voice/runtime` (the C API
// library of sherpa-onnx and ONNX Runtime for this platform, the speech detector and the session configs). Output:
// `.codebot-build/tauri-resources/voice/runtime`, with every file of the input except the Node addon
// (`VOICE_RUNTIME_ADDON`): the Rust voice host loads the C API library itself (`crates/voice/src/host/sherpa`).
// `tauri.release.conf.json` bundles `.codebot-build/tauri-resources/voice` as `voice`, which the shell gives the core as
// `resources.join("voice")` (Electron: `join(process.resourcesPath, "voice")`).
//
// macOS: the app runs with the hardened runtime and without `disable-library-validation`, so `dlopen` refuses a
// library that is not signed by the app's team. electron-builder signs `Resources/voice/runtime/*.dylib` for Electron;
// Tauri signs only the app's own binaries, so with `APPLE_SIGNING_IDENTITY` set (Tauri's signing identity, which
// must be in the keychain at this step) each staged library is signed here with that identity, the hardened runtime
// and a timestamp. Without it the libraries stay as they are (a development bundle).
//
// Run from the repository root: bun crates/tauri-shell/tools/stage-voice-runtime.ts
import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readdirSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import {
  VOICE_RUNTIME_ADDON,
  VOICE_SESSION_CONFIGS,
  VOICE_SPEECH_DETECTOR,
} from "../../../src/main/voice-model-service";

const SOURCE = resolve(".codebot-build/voice/runtime");
const TARGET = resolve(".codebot-build/tauri-resources/voice/runtime");

/** The libraries that the voice host loads, by platform: the C API of sherpa-onnx and ONNX Runtime. */
const LIBRARIES: Readonly<Record<string, readonly string[]>> = {
  darwin: ["libsherpa-onnx-c-api.dylib", "libonnxruntime.dylib"],
  linux: ["libsherpa-onnx-c-api.so", "libonnxruntime.so"],
  win32: ["sherpa-onnx-c-api.dll", "onnxruntime.dll"],
};

const libraries = LIBRARIES[process.platform];
if (!libraries)
  throw new Error(`The voice runtime is staged only on macOS, Windows and Linux, not ${process.platform}.`);
const required = [...libraries, VOICE_SPEECH_DETECTOR, ...Object.keys(VOICE_SESSION_CONFIGS)];
const missing = required.filter((name) => !existsSync(join(SOURCE, name)));
if (missing.length > 0) {
  throw new Error(`${SOURCE} lacks ${missing.join(", ")}: run \`bun scripts/prepare-voice.ts --runtime-only\` first.`);
}

rmSync(TARGET, { recursive: true, force: true });
mkdirSync(TARGET, { recursive: true });
const staged: string[] = [];
for (const entry of readdirSync(SOURCE, { withFileTypes: true })) {
  if (!entry.isFile() || entry.name === VOICE_RUNTIME_ADDON) continue;
  copyFileSync(join(SOURCE, entry.name), join(TARGET, entry.name));
  staged.push(entry.name);
}
console.log(`Staged the voice runtime in ${TARGET}: ${staged.sort().join(", ")}`);

const identity = process.env.APPLE_SIGNING_IDENTITY?.trim();
if (process.platform === "darwin" && identity) {
  for (const library of libraries) {
    const path = join(TARGET, library);
    try {
      execFileSync("codesign", ["--force", "--options", "runtime", "--timestamp", "--sign", identity, path], {
        stdio: "inherit",
      });
    } catch (error) {
      throw new Error(
        `Could not sign ${library} for the hardened runtime (is the signing certificate in the keychain?): ${String(error)}`,
      );
    }
  }
  console.log(`Signed ${libraries.join(", ")} with the app's identity.`);
} else if (process.platform === "darwin") {
  console.log("APPLE_SIGNING_IDENTITY is not set: the voice libraries are not signed (development bundle).");
}
