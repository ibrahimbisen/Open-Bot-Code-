// Checks the voice runtime of a Tauri bundle, as `scripts/verify-*-package.ts` check `voice/runtime` of the Electron
// packages. The argument is the `voice/runtime` folder: the staged one (`.codebot-build/tauri-resources/voice/runtime`)
// or the one inside a built bundle (macOS: `<App>.app/Contents/Resources/voice/runtime`).
//
// Checks: the C API library of sherpa-onnx and ONNX Runtime of this platform (Windows also
// `onnxruntime_providers_shared.dll`), the speech detector and the session configs are there; the Node addon is not
// (the Rust voice host loads the C API itself); each library is built for this machine's architecture; on Linux the C
// API library finds ONNX Runtime next to it (`$ORIGIN` in its run path).
//
// Run from the repository root: bun crates/tauri-shell/tools/verify-voice-runtime.ts <voice/runtime folder>
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import {
  VOICE_RUNTIME_ADDON,
  VOICE_SESSION_CONFIGS,
  VOICE_SPEECH_DETECTOR,
} from "../../../src/main/voice-model-service";

const LIBRARIES: Readonly<Record<string, readonly string[]>> = {
  darwin: ["libsherpa-onnx-c-api.dylib", "libonnxruntime.dylib"],
  linux: ["libsherpa-onnx-c-api.so", "libonnxruntime.so"],
  win32: ["sherpa-onnx-c-api.dll", "onnxruntime.dll", "onnxruntime_providers_shared.dll"],
};

/** The architectures in a library's header: Mach-O (thin or fat), ELF or PE. */
export function libraryArchitectures(bytes: Uint8Array): string[] {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const macho = (cpu: number): string => (cpu === 0x0100000c ? "arm64" : cpu === 0x01000007 ? "x64" : `cpu ${cpu}`);
  if (bytes.length >= 8 && view.getUint32(0, true) === 0xfeedfacf) return [macho(view.getUint32(4, true))];
  if (bytes.length >= 8 && view.getUint32(0, false) === 0xcafebabe) {
    const count = view.getUint32(4, false);
    return Array.from({ length: count }, (_, index) => macho(view.getUint32(8 + index * 20, false)));
  }
  if (bytes.length >= 20 && view.getUint32(0, false) === 0x7f454c46) {
    const machine = view.getUint16(18, true);
    return [machine === 0x3e ? "x64" : machine === 0xb7 ? "arm64" : `machine ${machine}`];
  }
  if (bytes.length >= 0x40 && view.getUint16(0, true) === 0x5a4d) {
    const header = view.getUint32(0x3c, true);
    if (header + 6 <= bytes.length && view.getUint32(header, true) === 0x00004550) {
      const machine = view.getUint16(header + 4, true);
      return [machine === 0x8664 ? "x64" : machine === 0xaa64 ? "arm64" : `machine ${machine}`];
    }
  }
  return [];
}

function main(folder: string): void {
  const libraries = LIBRARIES[process.platform];
  if (!libraries) throw new Error(`No voice runtime is bundled on ${process.platform}.`);
  const problems: string[] = [];
  for (const name of [...libraries, VOICE_SPEECH_DETECTOR, ...Object.keys(VOICE_SESSION_CONFIGS)]) {
    if (!existsSync(join(folder, name))) problems.push(`${name} is missing`);
  }
  if (existsSync(join(folder, VOICE_RUNTIME_ADDON))) problems.push(`${VOICE_RUNTIME_ADDON} must not be bundled`);
  for (const name of libraries) {
    const path = join(folder, name);
    if (!existsSync(path)) continue;
    const architectures = libraryArchitectures(readFileSync(path));
    if (!architectures.includes(process.arch)) {
      problems.push(`${name} is built for ${architectures.join(", ") || "no known architecture"}, not ${process.arch}`);
    }
  }
  if (process.platform === "linux") {
    const api = join(folder, "libsherpa-onnx-c-api.so");
    if (existsSync(api)) {
      const dynamic = execFileSync("readelf", ["-d", api], { encoding: "utf8" });
      if (!/\((?:RUNPATH|RPATH)\).*\$ORIGIN/u.test(dynamic))
        problems.push("libsherpa-onnx-c-api.so has no $ORIGIN run path");
    }
  }
  if (problems.length > 0) throw new Error(`The voice runtime in ${folder} is not usable:\n- ${problems.join("\n- ")}`);
  console.log(`The voice runtime in ${folder} is complete for ${process.platform} ${process.arch}.`);
}

if (import.meta.main) {
  const folder = process.argv[2];
  if (!folder) throw new Error("Usage: bun crates/tauri-shell/tools/verify-voice-runtime.ts <voice/runtime folder>");
  main(resolve(folder));
}
