// The Rust Team host against the real TypeScript TeamStore and file. Runs when a built codebot-core exists
// (CARGO_TARGET_DIR/debug/codebot-core), like the other rust-bridge tests.
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test builds a small request fake.
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import type { IncomingMessage } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Readable } from "node:stream";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { runCauseEffect } from "../../backend/effect-boundary";
import { RustBridgeClient } from "../rust-bridge/client";
import { type RustHostEffect, teamHostApi } from "../rust-bridge/team";
import { TeamStore } from "../team-store";
import { applyRustEffects, runRustFront } from "./rust-front";

const target = process.env.CARGO_TARGET_DIR ?? "";
const binary = join(target, "debug", process.platform === "win32" ? "codebot-core.exe" : "codebot-core");
const built = target !== "" && existsSync(binary);
const PASSWORD = "a long enough password";

function requestOf(method: string, url: string, body?: unknown, headers: Record<string, string> = {}): IncomingMessage {
  const stream = Readable.from(body === undefined ? [] : [Buffer.from(JSON.stringify(body))]);
  return Object.assign(stream, { method, url, headers, socket: { remoteAddress: "10.0.0.5" } }) as never;
}

describe.skipIf(!built || process.platform === "win32")("Rust Team host on a TypeScript TeamStore", () => {
  let dir = "";
  let client: RustBridgeClient;
  beforeAll(async () => {
    dir = await mkdtemp(join(tmpdir(), "team-front-"));
    client = new RustBridgeClient({ command: binary });
    await client.start();
  });
  afterAll(async () => {
    await client.stop();
    await rm(dir, { recursive: true, force: true });
  });

  it("signs in, reads the member routes, and logs out; TypeScript sees every change", async () => {
    const path = join(dir, "team.json");
    const store = new TeamStore(path);
    await runCauseEffect(store.initialize());
    await runCauseEffect(store.configure("Acme Team Server", "owner.one", PASSWORD));
    const host = teamHostApi(client);
    await host.config({ appVersion: "1.2.3" });
    const front = { host, store };
    const headers = { "codebot-protocol-version": "8", "codebot-app-version": "1.0.0" };

    // Public stage: identity (state needed), a route of TypeScript (unmatched), a bad protocol (426).
    const identity = await runRustFront(front, requestOf("GET", "/v1/identity", undefined, headers));
    expect(identity).toMatchObject({ kind: "json", status: 200, value: { serverName: "Acme Team Server" } });
    expect(await runRustFront(front, requestOf("GET", "/v1/agents", undefined, headers))).toEqual({
      kind: "unmatched",
    });
    expect(await runRustFront(front, requestOf("GET", "/v1/identity"))).toMatchObject({ kind: "json", status: 426 });

    // Sign in: the new session lands in the TypeScript store and in the file.
    const before = store.revision;
    const login = await runRustFront(
      front,
      requestOf("POST", "/v1/auth/login", { username: "owner.one", password: PASSWORD }, headers),
    );
    expect(login).toMatchObject({ kind: "json", status: 200 });
    const token = (login as { value: { sessionToken: string } }).value.sessionToken;
    expect(store.revision).toBeGreaterThan(before);
    const session = store.authenticateSession(token);
    expect(session?.member.username).toBe("owner.one");
    expect(JSON.parse(await readFile(path, "utf8")).hosts[0].sessions).toHaveLength(1);

    // Member routes with the session TypeScript authenticated.
    const authed = { ...headers, authorization: `Bearer ${token}` };
    if (!session) throw new Error("no session");
    const members = await runRustFront(front, requestOf("GET", "/v1/team/members", undefined, authed), { session });
    expect(members).toMatchObject({ kind: "json", status: 200 });
    expect((members as { value: unknown[] }).value).toHaveLength(1);
    const other = await runRustFront(front, requestOf("GET", "/v1/agents", undefined, authed), { session });
    expect(other).toEqual({ kind: "unmatched" });

    // A WebRTC peer (a session in TypeScript memory only): Rust lists it, and its revoke closes it in TypeScript.
    const peer = store.openRemoteSession({
      sessionId: "rtc-1",
      membershipId: "m-rtc",
      userId: "rtc.user",
      role: "member",
    });
    const listed = await runRustFront(front, requestOf("GET", "/v1/team/sessions", undefined, authed), { session });
    expect((listed as { value: Array<{ id: string }> }).value.map((entry) => entry.id)).toContain("rtc-1");
    const withPeer = await runRustFront(front, requestOf("GET", "/v1/team/members", undefined, authed), { session });
    expect((withPeer as { value: Array<{ username: string }> }).value.map((entry) => entry.username)).toContain(
      "rtc.user",
    );
    const revoked = await runRustFront(front, requestOf("DELETE", "/v1/team/sessions/rtc-1", undefined, authed), {
      session,
    });
    expect(revoked).toMatchObject({ kind: "empty", status: 204 });
    expect(store.authenticateSession(peer.sessionToken)?.sessionId).toBe("rtc-1");
    await applyRustEffects((revoked as { effects: RustHostEffect[] }).effects, {
      closeRemoteSession: (sessionId) => store.closeRemoteSession(sessionId),
      refreshPresence: () => {},
    });
    expect(store.authenticateSession(peer.sessionToken)).toBeNull();

    // An invitation made by TypeScript, joined through Rust: the member exists for TypeScript afterwards.
    const invite = await runCauseEffect(store.createInvite("member"));
    const joined = await runRustFront(
      front,
      requestOf("POST", "/v1/join", { inviteToken: invite.token, username: "friend.one", password: PASSWORD }, headers),
    );
    expect(joined).toMatchObject({ kind: "json", status: 201 });
    expect(store.listMembers().map((member) => member.username)).toContain("friend.one");

    // Logout: Rust answers 204 with the session effects, TypeScript no longer knows the token.
    const out = await runRustFront(front, requestOf("POST", "/v1/auth/logout", undefined, authed), { session });
    expect(out).toMatchObject({ kind: "empty", status: 204 });
    expect((out as { effects: Array<{ kind: string }> }).effects.map((effect) => effect.kind)).toContain(
      "revokeBrowserViewSession",
    );
    expect(store.authenticateSession(token)).toBeNull();
  }, 60_000);
});
