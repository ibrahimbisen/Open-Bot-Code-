// Records TS CuaDriverRuntime behaviour (states, MCP server config) and the permission-result parsers for the Rust conformance
// tests. Run from the repo root: bun crates/remote/tests/golden/record-cua.mjs
import { spawn } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { CuaDriverRuntime } from "../../../../src/main/cua-driver-runtime.ts";

const root = mkdtempSync(join(tmpdir(), "cua-golden-"));
const fakeSpawn = () => spawn("sh", ["-c", "cat >/dev/null"], { stdio: ["pipe", "pipe", "pipe"] });
const run = (e) => Effect.runPromise(e);

async function scenario(name, opts, readPermissions) {
  const dir = join(root, name);
  const runtime = new CuaDriverRuntime({
    executable: opts.executable === undefined ? "/fake/cua-driver" : opts.executable,
    endpoint: { kind: "unix-socket", directory: dir },
    supported: opts.supported ?? true,
    hostBundleId: "com.example.host",
    platform: "darwin",
    spawnProcess: fakeSpawn,
    waitForSocket: async () => {},
    readPermissions,
  });
  const states = [];
  runtime.onStateChanged((s) => states.push(s));
  const state = await run(runtime.state());
  const config = runtime.mcpServerForProviders();
  const out = {
    name,
    state,
    states,
    missing: runtime.missingPermissions(),
    running: runtime.running(),
    mcpServerForProviders: config ? JSON.parse(JSON.stringify(config).replaceAll(dir, "<DIR>")) : null,
  };
  await run(runtime.stop());
  return out;
}
const all = (screen, access) => async () => [
  { id: "screen-recording", granted: screen },
  { id: "accessibility", granted: access },
];
const scenarios = [
  await scenario("ready", {}, all(true, true)),
  await scenario("screen-only", {}, all(true, false)),
  await scenario("none", {}, all(false, false)),
  await scenario("read-fails", {}, async () => {
    throw new Error("boom");
  }),
  await scenario("unsupported", { supported: false }, all(true, true)),
  await scenario("driver-missing", { executable: null }, all(true, true)),
];

// The private parsers, cut out of the TS source and run as they are.
const source = readFileSync(new URL("../../../../src/main/cua-driver-runtime.ts", import.meta.url), "utf8");
const from = source.indexOf("function waylandBackendFailed");
const to = source.indexOf("function waitForDriverSocket");
const code = new Bun.Transpiler({ loader: "ts" }).transformSync(source.slice(from, to));
const factory = new Function(
  "isDynamicRecord",
  "requiredPermissions",
  "WAYLAND_BACKEND_CHECK",
  `${code}\nreturn { waylandBackendFailed, readPermissionResult };`,
);
const isDynamicRecord = (v) => typeof v === "object" && v !== null && !Array.isArray(v);
const required = (p) => (p === "darwin" ? ["screen-recording", "accessibility"] : []);
const { waylandBackendFailed, readPermissionResult } = factory(isDynamicRecord, required, "wayland_backend");
const results = [
  { structuredContent: { screen_recording: true, accessibility: true } },
  { structuredContent: { screenRecording: "granted", accessibility: "authorized" } },
  { structuredContent: { screen_capture: { granted: true }, accessibility: "denied" } },
  { screenCapture: false, accessibility: true },
  { structuredContent: "nope", screen_recording: true },
  { structuredContent: {} },
  "text",
  null,
  { structuredContent: { screen_recording: 1, accessibility: "yes" } },
];
const permissionResults = results.map((input) => ({ input, darwin: readPermissionResult(input, "darwin"), linux: readPermissionResult(input, "linux") }));
const waylandCases = [
  { structuredContent: { checks: [{ name: "wayland_backend", status: "fail" }] } },
  { structuredContent: { checks: [{ name: "wayland_backend", status: "pass" }] } },
  { structuredContent: { checks: [{ name: "other", status: "fail" }] } },
  { structuredContent: {} },
  {},
  null,
].map((input) => ({ input, failed: waylandBackendFailed(input) }));

writeFileSync(new URL("./golden-cua.json", import.meta.url), `${JSON.stringify({ scenarios, permissionResults, waylandCases }, null, 2)}\n`);
console.log("recorded", scenarios.length, "scenarios");
process.exit(0);
