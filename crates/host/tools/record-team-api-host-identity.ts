// biome-ignore-all lint: fixture recorder, run by hand with bun.
// Records `route-host-admin.ts` (`/v1/admin/host/identity`) of the TypeScript Team API server (setup:
// `team-api-recorder.ts`) with an `admin.identity` that takes every parsed change, and fails with "The host is busy."
// for the server name "Busy server" (the Rust replay's host does the same; the parsing and the route are real).
// Writes `tests/fixtures/team-api-host-identity.json`, replayed by `crates/core/tests/team_api_routes.rs`. Owner SRV3.
//   . $OBC/tools/env.sh; export OBC; $OBC/tools/heavy.sh ~/.bun/bin/bun crates/host/tools/record-team-api-host-identity.ts

const { record, owner, member, post, SIGN_IN, Effect } = await import("./team-api-recorder");
const { RemoteWorkflowError } = await import("../../../src/main/remote-service-effects");

const changes: unknown[] = [];
const identity = {
  updateIdentity: (input: { serverName?: string }) => {
    changes.push(input);
    return input.serverName === "Busy server"
      ? Effect.fail(new RemoteWorkflowError({ cause: new Error("The host is busy.") }))
      : Effect.void;
  },
};

// A 1x1 PNG.
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
const CAP = "host-admin-v1";
const R = "/v1/admin/host/identity";
const ask = (name: string, body: unknown, headers: Record<string, string> = owner(CAP)) => post(name, R, body, headers);
const entries = [
  ...SIGN_IN,
  ask("identity without the capability", { serverName: "New name" }, owner()),
  ask("identity as a member", { serverName: "New name" }, member(CAP)),
  ask("identity with bad JSON", "{nope"),
  ask("rename the server", { serverName: "New name" }),
  ask("a name too short", { serverName: " a " }),
  ask("a name that is not text", { serverName: 5 }),
  ask("no change", {}),
  ask("only an appearance (ignored by the route)", { appearance: { shape: "circle", color: null } }),
  ask("a logo", { logo: { mimeType: "image/png", data: PNG } }),
  ask("a logo of an unknown type", { logo: { mimeType: "image/tiff", data: PNG } }),
  ask("a logo that is not an image", { logo: { mimeType: "image/png", data: "aGVsbG8=" } }),
  ask("a logo without data", { logo: { mimeType: "image/png" } }),
  ask("no logo", { logo: null }),
  ask("the host fails", { serverName: "Busy server" }),
  { name: "GET of the route", method: "GET", target: R, headers: owner(CAP) },
];

await record("team-api-host-identity.json", { admin: { identity } }, entries);
