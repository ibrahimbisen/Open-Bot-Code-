// Records TS behaviour for the Rust conformance tests. Run from the repo root: bun crates/remote/tests/golden/record.mjs
import { chmodSync, mkdirSync, mkdtempSync, writeFileSync as w, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { resolveCuaDriver } from "../../../../src/main/cua-driver-artifact.ts";
import { cuaDriverCommandAlias, resolveCuaDriverEndpoint } from "../../../../src/main/cua-driver-runtime.ts";
import { resolveRemoteDesktopRuntime } from "../../../../src/main/remote-desktop-runtime-artifact.ts";
import { sunshinePasswordHash } from "../../../../src/main/sunshine-moonlight-runtime.ts";

const out = new URL("./golden.json", import.meta.url);
const hash = [
  ["pw", "salt"],
  ["correct horse", "0123456789abcdef0123456789abcdef"],
  ["ünï", "x"],
].map(([p, s]) => ({
  password: p,
  salt: s,
  hash: sunshinePasswordHash(p, s),
}));
const endpoints = [];
for (const input of [
  {
    platform: "darwin",
    userDataPath: "/Users/a/Library/Application Support/Open Bot Code",
    temporaryDirectory: "/var/folders/xy/T",
  },
  {
    platform: "linux",
    userDataPath: "/home/a/.config/obc",
    temporaryDirectory: "/tmp",
    runtimeDirectory: "/run/user/1000",
  },
  { platform: "linux", userDataPath: "/home/a/.config/obc", temporaryDirectory: "/tmp", runtimeDirectory: "relative" },
])
  endpoints.push({ input, output: await Effect.runPromise(resolveCuaDriverEndpoint(input)) });
const aliases = [
  { platform: "linux", isPackaged: true, appImagePath: "/x.AppImage", userDataPath: "/u" },
  { platform: "linux", isPackaged: false, appImagePath: "/x.AppImage", userDataPath: "/u" },
  { platform: "darwin", isPackaged: true, appImagePath: "/x", userDataPath: "/u" },
].map((input) => ({ input, output: cuaDriverCommandAlias(input) }));

// resolveCuaDriver against a real temp tree.
const root = mkdtempSync(join(tmpdir(), "remote-golden-"));
const bin = join(root, "build", "cua-driver", "darwin", "arm64");
mkdirSync(bin, { recursive: true });
w(join(bin, "cua-driver"), "#!/bin/sh\n");
chmodSync(join(bin, "cua-driver"), 0o755);
const resolveInput = {
  isPackaged: false,
  resourcesPath: join(root, "res"),
  sourceRoot: root,
  platform: "darwin",
  architecture: "arm64",
  homeDirectory: join(root, "home"),
  pathVariable: "",
};
const resolved = await Effect.runPromise(resolveCuaDriver(resolveInput));
const unsupported = await Effect.runPromise(resolveCuaDriver({ ...resolveInput, platform: "freebsd" }));
const missing = await Effect.runPromise(resolveCuaDriver({ ...resolveInput, sourceRoot: join(root, "none") }));
const runtimePaths = [];
for (const [platform, architecture] of [
  ["darwin", "arm64"],
  ["win32", "x64"],
  ["linux", "x64"],
  ["win32", "arm64"],
]) {
  const rr = join(root, "rt", platform, architecture);
  runtimePaths.push({ platform, architecture, root: rr });
}
const resolveDesktop = async (platform, architecture, overrideRoot) =>
  Effect.runPromise(
    resolveRemoteDesktopRuntime({
      isPackaged: false,
      resourcesPath: "/r",
      sourceRoot: "/nonexistent",
      platform,
      architecture,
      overrideRoot,
    }),
  );
const desktopMissing = await resolveDesktop("darwin", "arm64");
writeFileSync(
  out,
  JSON.stringify(
    {
      hash,
      endpoints,
      aliases,
      cuaResolve: { rootRelative: { found: resolved?.slice(root.length) ?? null, unsupported, missing: missing } },
      desktopMissing,
    },
    null,
    2,
  ) + "\n",
);
console.log("recorded");
