// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records the OpenCode server setting helpers (packages/contracts/src/ipc-opencode-server.ts, the parsers of
// src/main/ipc/provider-handlers.ts, src/main/opencode-server-store.ts) and checkOpenCodeServer against a local
// scripted HTTP server into tests/fixtures/opencode-server.cases.json for opencode_server.rs.
// Run: bun crates/providers/tests/ts/record-opencode-server.ts

import { mock } from "bun:test";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { openCodeServerUrl, openCodeServerVersionSupported } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { checkOpenCodeServer } from "../../../../src/backend/opencode-remote-server";
import { createOpenCodeServerPreferenceStore, openCodeServerControl } from "../../../../src/main/opencode-server-store";

const urls = [
  "",
  "  ",
  "localhost:4096",
  "http://192.168.1.20:4096/",
  "https://example.com/base///",
  "HTTP://Example.COM:80/x/",
  "ftp://x",
  "http://user:pw@x",
  "http://x/?a=1",
  "http://x/#h",
  "http://x/?",
  "x y",
  "http://",
  "[::1]:4096",
  "http://x/a b",
  "mailto:a@b",
  `http://${"a".repeat(2050)}`,
  "https://example.com:443",
  "http://ünïcode.com/p",
];
const versions = ["2.0.0", "v2.1", "V3", "1.9.9", "10", "abc", "", " 2", "-3", "+2", "2x", "v", "1e3"];

// provider-handlers.ts reaches Electron through define-ipc-group; the parsers need none of it.
mock.module("electron", () => ({
  ipcMain: { handle() {}, on() {} },
  BrowserWindow: class {},
  app: {},
  webContents: {},
}));
const { providerIpcHandlers } = await import("../../../../src/main/ipc/provider-handlers");
const { handlerGuards } = await import("../../../../src/main/ipc/define-ipc-group");
const handlerSet = providerIpcHandlers({
  service: {} as never,
  providerRuntimes: {} as never,
  credentials: {} as never,
  openCodeServer: { get: () => null, set: (u: unknown) => Effect.succeed(u), check: async (i: unknown) => i } as never,
  openLink: async () => {},
  signInPages: { opened: () => {}, forget: () => {} },
}).providers as Record<string, unknown>;
const decodeOf = (name: string) => handlerGuards(handlerSet[name])!.decode as (v: unknown) => unknown;
const attempt = (run: () => unknown) => {
  try {
    return { ok: run() };
  } catch (error) {
    return { error: (error as Error).message };
  }
};
const updateInputs: unknown[] = [
  null,
  5,
  {},
  { mode: "x" },
  { mode: "local" },
  { mode: "local", url: "", username: "", folder: "" },
  { mode: "remote", url: "a", username: "u", folder: "f", password: null, clearPassword: true },
  { mode: "remote", url: "a", username: "u", folder: "f", password: "p", clearPassword: "yes" },
  { mode: "remote", url: 1, username: "u", folder: "f", password: null },
  { mode: "remote", url: "a", username: "u".repeat(257), folder: "f", password: null },
  { mode: "remote", url: "a", username: "u", folder: "f", password: 3 },
  { mode: "remote", url: "a", username: "u", folder: "f" },
];
const checkInputs: unknown[] = [
  null,
  [],
  { url: "a", username: "u" },
  { url: "a", username: "u", password: null },
  { url: "a", username: "u", password: "p" },
  { url: "a" },
  { url: "a", username: "u", password: 1 },
];
const parsers = {
  update: updateInputs.map((input) => ({ input, out: attempt(() => decodeOf("setOpenCodeServer")!(input)) })),
  check: checkInputs.map((input) => ({ input, out: attempt(() => decodeOf("checkOpenCodeServer")!(input)) })),
};

const folder = mkdtempSync(join(tmpdir(), "oc-server-"));
const secrets = new Map<string, string>();
const credentials = {
  secret: (name: string) => secrets.get(name) ?? null,
  setSecrets: (changes: [string, string | null][]) =>
    Effect.sync(() => {
      for (const [name, value] of changes) value === null ? secrets.delete(name) : secrets.set(name, value);
    }),
};
const store = createOpenCodeServerPreferenceStore(join(folder, "s.json"));
let changes = 0;
const control = openCodeServerControl(store, credentials as never, () => Effect.sync(() => void changes++));
const updates = [
  { mode: "local", url: "", username: "", folder: "", password: null, clearPassword: false },
  { mode: "remote", url: "", username: "", folder: "", password: null, clearPassword: false },
  { mode: "remote", url: "ftp://x", username: "", folder: "", password: null, clearPassword: false },
  { mode: "remote", url: " localhost:4096/ ", username: " me ", folder: " /w ", password: "pw", clearPassword: false },
  { mode: "remote", url: "localhost:4096", username: "me", folder: "/w", password: "", clearPassword: false },
  { mode: "remote", url: "localhost:4096", username: "", folder: "", password: null, clearPassword: false },
  { mode: "remote", url: "localhost:4096", username: "", folder: "", password: null, clearPassword: true },
  { mode: "local", url: "localhost:4096", username: "", folder: "", password: null, clearPassword: false },
  { mode: "local", url: "", username: "x".repeat(300), folder: "", password: null, clearPassword: false },
];
const sets = [];
for (const update of updates) {
  const before = changes;
  const result = await Effect.runPromise(Effect.result(control.set(update as never)));
  const { readFileSync, existsSync } = await import("node:fs");
  sets.push({
    update,
    out:
      result._tag === "Success"
        ? { ok: result.success }
        : { error: String((result.failure as { cause?: Error }).cause?.message) },
    changed: changes !== before,
    password: secrets.get("codebot:opencode-server-password") ?? null,
    file: existsSync(join(folder, "s.json")) ? readFileSync(join(folder, "s.json"), "utf8") : null,
    resolve: control.resolve(),
  });
}
const decodes = [];
for (const [index, input] of [
  null,
  {},
  { version: 2, mode: "local" },
  { version: 1, mode: "x" },
  { version: 1, mode: "remote", url: 5, username: "u" },
  { version: 1, mode: "local", url: "a", username: "b", folder: "c", extra: 1 },
].entries()) {
  const path = join(folder, `d${index}.json`);
  writeFileSync(path, JSON.stringify(input));
  const s = createOpenCodeServerPreferenceStore(path);
  await Effect.runPromise(Effect.result(s.load()));
  decodes.push({ input, out: s.get() });
}

type Route = { status: number; body: string } | "drop";
const scenarios: Array<{
  name: string;
  routes: Record<string, Route>;
  url?: string;
  username?: string;
  password?: string | null;
}> = [
  { name: "connected", routes: { "/api/info": { status: 200, body: JSON.stringify({ version: "2.3.1" }) } } },
  {
    name: "connected-password",
    routes: { "/api/info": { status: 200, body: JSON.stringify({ version: "v2.0.0" }) } },
    password: "secret",
    username: "",
  },
  {
    name: "connected-user",
    routes: { "/api/info": { status: 200, body: JSON.stringify({ version: "2" }) } },
    password: "pw",
    username: "me",
  },
  { name: "outdated", routes: { "/api/info": { status: 200, body: JSON.stringify({ version: "1.4.0" }) } } },
  { name: "no-version", routes: { "/api/info": { status: 200, body: JSON.stringify({ name: "x" }) } } },
  { name: "empty", routes: { "/api/info": { status: 200, body: "" } } },
  { name: "unauthorized", routes: { "/api/info": { status: 401, body: "no" } } },
  { name: "forbidden", routes: { "/api/info": { status: 403, body: "" } } },
  {
    name: "legacy",
    routes: {
      "/api/info": { status: 404, body: "nope" },
      "/global/health": { status: 200, body: JSON.stringify({ version: "1.2.0" }) },
    },
  },
  {
    name: "legacy-none",
    routes: { "/api/info": { status: 500, body: "{}" }, "/global/health": { status: 500, body: "" } },
  },
  {
    name: "not-json",
    routes: {
      "/api/info": { status: 200, body: "<html>" },
      "/global/health": { status: 200, body: '{"version":"0.9"}' },
    },
  },
  { name: "redirect", routes: { "/api/info": { status: 302, body: "" } } },
  { name: "unreachable", routes: {}, url: "http://127.0.0.1:9" },
  { name: "invalid", routes: {}, url: "ftp://x" },
];
const checks = [];
for (const scenario of scenarios) {
  const seen: Array<{ path: string; authorization: string | null }> = [];
  const server = Bun.serve({
    port: 0,
    fetch(request) {
      const path = new URL(request.url).pathname;
      seen.push({ path, authorization: request.headers.get("authorization") });
      const route = scenario.routes[path];
      if (!route || route === "drop") return new Response("missing", { status: 404 });
      return new Response(route.body, {
        status: route.status,
        headers: route.status === 302 ? { location: "/x" } : {},
      });
    },
  });
  const url = scenario.url ?? `http://127.0.0.1:${server.port}/`;
  const out = await checkOpenCodeServer(
    { url, username: scenario.username ?? "opencode", password: scenario.password ?? null },
    2000,
  );
  server.stop(true);
  checks.push({
    name: scenario.name,
    routes: scenario.routes,
    username: scenario.username ?? "opencode",
    password: scenario.password ?? null,
    remoteUrl: scenario.url ?? null,
    out,
    seen,
  });
}

const out = {
  urls: urls.map((value) => ({ value, out: openCodeServerUrl(value) })),
  versions: versions.map((value) => ({ value, out: openCodeServerVersionSupported(value) })),
  parsers,
  sets,
  decodes,
  checks,
};
writeFileSync(resolve(import.meta.dir, "../fixtures/opencode-server.cases.json"), `${JSON.stringify(out, null, 1)}\n`);
console.log("wrote", out.urls.length, "urls,", sets.length, "sets,", checks.length, "checks");
