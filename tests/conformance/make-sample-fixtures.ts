// Fixtures need distinct (method, params) pairs: the stub answers by that key.
// Writes the starter fixtures. They are hand-written samples that follow the contract types.
// Real recordings come from `recordFixture` in record.ts; replace samples with recordings over time.
// Usage: bun tests/conformance/make-sample-fixtures.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const dir = join(dirname(fileURLToPath(import.meta.url)), "fixtures");
mkdirSync(dir, { recursive: true });

const scope = { agentId: "agent-1" };
const wrap = (payload: unknown) => ({ serverId: "local", payload });
const entry = (name: string, kind: "file" | "directory") => ({
  name,
  path: `/work/${name}`,
  kind,
  size: kind === "file" ? 120 : 0,
  modifiedAt: 1760000000000,
  symlink: false,
});
const ok = (result: unknown) => ({ result });
const fail = (code: number, message: string) => ({ error: { code, message } });

type Sample = { name: string; method: string; params?: unknown; events?: unknown[]; outcome: unknown };
const samples: Sample[] = [
  { name: "echo-object", method: "echo", params: { a: 1, b: ["x", null] }, outcome: ok({ a: 1, b: ["x", null] }) },
  { name: "echo-string", method: "echo", params: "hello", outcome: ok("hello") },
  { name: "echo-null", method: "echo", params: null, outcome: ok(null) },
  {
    name: "unknown-method",
    method: "no.such.endpoint",
    params: {},
    outcome: fail(-32601, "No endpoint named no.such.endpoint."),
  },
  {
    name: "sleep-bad-params",
    method: "debug.sleep",
    params: { ms: "soon" },
    outcome: fail(-32602, "ms must be a number"),
  },
  {
    name: "emit-two-events",
    method: "debug.emit",
    params: { count: 2, channel: "debug:event" },
    events: [
      { event: "debug:event", payload: { index: 0 } },
      { event: "debug:event", payload: { index: 1 } },
    ],
    outcome: ok({ emitted: 2 }),
  },
  { name: "emit-none", method: "debug.emit", params: { count: 0 }, outcome: ok({ emitted: 0 }) },
  {
    name: "app-get-info",
    method: "app:get-info",
    params: null,
    outcome: ok({ name: "CodeBot", version: "1.2.3", platform: "darwin", variant: "production" }),
  },
  {
    name: "app-approval-automation",
    method: "app:get-approval-automation",
    params: null,
    outcome: ok({ defaultAutoApprove: false, autoApproveOverrides: { "agent-1": true } }),
  },
  {
    name: "explorer-roots",
    method: "explorer:roots",
    params: wrap(scope),
    outcome: ok({ roots: [{ path: "/work", name: "work" }], separator: "/" }),
  },
  {
    name: "explorer-roots-windows",
    method: "explorer:roots",
    params: wrap({ agentId: "agent-win" }),
    outcome: ok({ roots: [{ path: "C:\\work", name: "work" }], separator: "\\" }),
  },
  {
    name: "explorer-list",
    method: "explorer:list",
    params: wrap({ scope, path: "/work" }),
    outcome: ok({
      path: "/work",
      entries: [entry("src", "directory"), entry("a.txt", "file")],
      offset: 0,
      total: 2,
      more: false,
    }),
  },
  {
    name: "explorer-list-paged",
    method: "explorer:list",
    params: wrap({ scope, path: "/work", offset: 100 }),
    outcome: ok({ path: "/work", entries: [], offset: 100, total: 100, more: false }),
  },
  {
    name: "explorer-stat-file",
    method: "explorer:stat",
    params: wrap({ scope, path: "/work/a.txt" }),
    outcome: ok(entry("a.txt", "file")),
  },
  {
    name: "explorer-stat-missing",
    method: "explorer:stat",
    params: wrap({ scope, path: "/work/none" }),
    outcome: ok(null),
  },
  {
    name: "explorer-rename",
    method: "explorer:rename",
    params: wrap({ scope, path: "/work/a.txt", name: "b.txt" }),
    outcome: ok(entry("b.txt", "file")),
  },
  { name: "explorer-trash", method: "explorer:trash", params: wrap({ scope, path: "/work/b.txt" }), outcome: ok(null) },
  { name: "explorer-reveal", method: "explorer:reveal", params: wrap({ scope, path: "/work/src" }), outcome: ok(null) },
  {
    name: "explorer-watch-with-change-event",
    method: "explorer:watch",
    params: wrap({ scope, expanded: ["/work"] }),
    events: [
      {
        event: "explorer:changed",
        payload: {
          serverId: "local",
          scope,
          directories: ["/work"],
          files: [],
          roots: false,
          git: true,
          overflow: false,
        },
      },
    ],
    outcome: ok(null),
  },
  { name: "explorer-unwatch", method: "explorer:unwatch", params: wrap(scope), outcome: ok(null) },
  {
    name: "explorer-create-denied",
    method: "explorer:create",
    params: { bad: true },
    outcome: fail(-32602, "invalid payload"),
  },
];

samples.forEach((s, i) => {
  const fixture = {
    format: 1,
    name: s.name,
    source: "sample",
    method: s.method,
    params: s.params ?? null,
    events: s.events ?? [],
    outcome: s.outcome,
  };
  writeFileSync(join(dir, `${String(i + 1).padStart(3, "0")}-${s.name}.json`), `${JSON.stringify(fixture, null, 2)}\n`);
});
console.log(`Wrote ${samples.length} fixtures.`);
