// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test builds small fakes for the request, the store and the Rust host.
import type { IncomingMessage } from "node:http";
import { Readable } from "node:stream";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { RustHostHandled, RustHostRequest } from "../rust-bridge/team";
import { HttpError } from "./http-error";
import {
  applyRustEffects,
  type RustFront,
  type RustFrontStore,
  RustFrontUnavailable,
  runRustFront,
} from "./rust-front";

function requestOf(method: string, url: string, body?: string, headers: Record<string, string> = {}): IncomingMessage {
  const stream = Readable.from(body === undefined ? [] : [Buffer.from(body)]);
  return Object.assign(stream, { method, url, headers, socket: { remoteAddress: "10.0.0.5" } }) as never;
}

function fakeStore(initial = "{}\n") {
  const state = {
    text: initial,
    revision: 1,
    adopted: [] as string[],
    conflictOnce: false,
    remote: [] as ReturnType<RustFrontStore["remoteSessionSnapshot"]>,
  };
  const store: RustFrontStore = {
    get revision() {
      return state.revision;
    },
    exportFileText: () => state.text,
    adoptFileText: (text, revision) =>
      Effect.sync(() => {
        if (state.conflictOnce) {
          state.conflictOnce = false;
          state.revision += 1;
          state.text = '{"other":true}\n';
          return false;
        }
        if (revision !== state.revision) return false;
        state.text = text;
        state.revision += 1;
        state.adopted.push(text);
        return true;
      }),
    authenticateSession: () => null,
    isRemoteSessionToken: () => false,
    remoteSessionSnapshot: () => state.remote,
  };
  return { state, store };
}

function fakeHost(answers: RustHostHandled[]) {
  const calls: Array<RustHostRequest & { state?: string; session?: unknown }> = [];
  return {
    calls,
    host: {
      handle: (request: RustHostRequest & { state?: string; session?: unknown }) => {
        calls.push(request);
        const next = answers.shift();
        return next ? Promise.resolve(next) : Promise.reject(new Error("no answer left"));
      },
      config: () => Promise.resolve(null),
    },
  };
}

const json = (status: number, value: unknown, effects: unknown[] = []): RustHostHandled => ({
  outcome: { kind: "json", status, value, effects } as never,
  state: null,
});

describe("runRustFront", () => {
  it("asks for the state, then the body, then answers and saves the changed file", async () => {
    const { state, store } = fakeStore('{"v":1}\n');
    const { calls, host } = fakeHost([
      { outcome: { kind: "needState" }, state: null },
      { outcome: { kind: "needBody" }, state: null },
      { outcome: { kind: "json", status: 200, value: { ok: 1 }, effects: [] }, state: '{"v":2}\n' },
    ]);
    const front: RustFront = { host, store };
    const request = requestOf("POST", "/v1/auth/login", '{"a":1}', { host: "x", "x-n": "y" });
    const outcome = await runRustFront(front, request);
    expect(outcome).toEqual({ kind: "json", status: 200, value: { ok: 1 }, effects: [] });
    expect(calls).toHaveLength(3);
    expect(calls[0]).toMatchObject({
      method: "POST",
      target: "/v1/auth/login",
      remoteAddress: "10.0.0.5",
      headers: [
        ["host", "x"],
        ["x-n", "y"],
      ],
    });
    expect(calls[0]).not.toHaveProperty("state");
    expect(calls[1]).toMatchObject({ state: '{"v":1}\n' });
    expect(calls[2]).toMatchObject({ state: '{"v":1}\n', bodyBase64: Buffer.from('{"a":1}').toString("base64") });
    expect(state.text).toBe('{"v":2}\n');
  });

  it("runs again on the new data when another change was saved meanwhile", async () => {
    const { state, store } = fakeStore('{"v":1}\n');
    state.conflictOnce = true;
    const { calls, host } = fakeHost([
      { outcome: { kind: "needState" }, state: null },
      { outcome: { kind: "json", status: 204, value: null, effects: [] }, state: '{"stale":true}\n' },
      { outcome: { kind: "json", status: 204, value: null, effects: [] }, state: '{"merged":true}\n' },
    ]);
    await runRustFront({ host, store }, requestOf("POST", "/v1/auth/logout"));
    expect(calls[2]).toMatchObject({ state: '{"other":true}\n' });
    expect(state.text).toBe('{"merged":true}\n');
  });

  it("sends the WebRTC sessions with the state, read again after a conflict, and the rate-limit source", async () => {
    const { state, store } = fakeStore('{"v":1}\n');
    const first = { sessionId: "r1", member: { id: "m1" }, createdAt: "a", sessionExpiresAt: "b" };
    const second = { sessionId: "r2", member: { id: "m2" }, createdAt: "a", sessionExpiresAt: "b" };
    state.remote = [first];
    state.conflictOnce = true;
    const { calls, host } = fakeHost([
      { outcome: { kind: "needState" }, state: null },
      { outcome: { kind: "empty", status: 204, effects: [] }, state: '{"stale":true}\n' },
      { outcome: { kind: "empty", status: 204, effects: [] }, state: null },
    ]);
    const original = store.adoptFileText;
    store.adoptFileText = (text, revision) => {
      state.remote = [first, second];
      return original(text, revision);
    };
    await runRustFront({ host, store }, requestOf("DELETE", "/v1/team/sessions/r1"), { rateLimitSource: "webrtc:r1" });
    expect(calls[0]).not.toHaveProperty("remoteSessions");
    expect(calls.map((call) => call.rateLimitSource)).toEqual(["webrtc:r1", "webrtc:r1", "webrtc:r1"]);
    expect((calls[1] as { remoteSessions?: unknown }).remoteSessions).toEqual([first]);
    expect((calls[2] as { remoteSessions?: unknown }).remoteSessions).toEqual([first, second]);
  });

  it("passes the session and reads presence only for the presence route", async () => {
    const { store } = fakeStore();
    const session = { member: { id: "m1" }, sessionId: "s1", sessionExpiresAt: "2027-01-01T00:00:00.000Z" };
    const { calls, host } = fakeHost([json(200, {}), json(200, {})]);
    let reads = 0;
    const presence = () => {
      reads += 1;
      return { members: [] };
    };
    await runRustFront({ host, store }, requestOf("GET", "/v1/me"), { session, presence });
    await runRustFront({ host, store }, requestOf("GET", "/v1/team/presence?x=1"), { session, presence });
    expect(reads).toBe(1);
    expect(calls[0]).toMatchObject({ session });
    expect(calls[0]).not.toHaveProperty("presence");
    expect(calls[1]).toMatchObject({ presence: { members: [] } });
  });

  it("says unavailable before the body is read, and passes the error after", async () => {
    const { store } = fakeStore();
    const down = { handle: () => Promise.reject(new Error("bridge down")), config: () => Promise.resolve(null) };
    await expect(runRustFront({ host: down, store }, requestOf("GET", "/v1/identity"))).rejects.toBeInstanceOf(
      RustFrontUnavailable,
    );
    let count = 0;
    const late = {
      handle: () => {
        count += 1;
        return count === 1
          ? Promise.resolve({ outcome: { kind: "needBody" }, state: null } as RustHostHandled)
          : Promise.reject(new Error("died"));
      },
      config: () => Promise.resolve(null),
    };
    await expect(runRustFront({ host: late, store }, requestOf("POST", "/v1/join", "{}"))).rejects.toThrow("died");
  });

  it("refuses a body over 1 MiB", async () => {
    const { store } = fakeStore();
    const { host } = fakeHost([{ outcome: { kind: "needBody" }, state: null }]);
    const big = requestOf("POST", "/v1/join", "x".repeat(1024 * 1024 + 1));
    await expect(runRustFront({ host, store }, big)).rejects.toMatchObject({ status: 413 });
    await expect(runRustFront({ host, store }, big)).rejects.toBeInstanceOf(Error);
    expect(new HttpError(1, "")).toBeInstanceOf(Error);
  });

  it("gives up when the answer never settles", async () => {
    const { store } = fakeStore();
    const loop = {
      handle: () => Promise.resolve({ outcome: { kind: "needState" }, state: null } as RustHostHandled),
      config: () => Promise.resolve(null),
    };
    await expect(runRustFront({ host: loop, store }, requestOf("GET", "/v1/identity"))).rejects.toMatchObject({
      status: 503,
    });
  });
});

describe("applyRustEffects", () => {
  it("runs the effects in order against the host parts that exist", async () => {
    const log: string[] = [];
    const ok = (name: string) => () => Effect.sync(() => void log.push(name));
    await applyRustEffects(
      [
        { kind: "closeRemoteSession", sessionId: "s1" },
        { kind: "sessionRevoked", sessionId: "s1" },
        { kind: "revokeRemoteScreenSession", sessionId: "s1" },
        { kind: "releaseBrowserControlSession", sessionId: "s1" },
        { kind: "revokeBrowserViewSession", sessionId: "s1" },
        { kind: "revokeRemoteScreenMember", memberId: "m1" },
        { kind: "releaseBrowserControlMember", memberId: "m1" },
        { kind: "refreshPresence" },
      ],
      {
        remoteScreen: { revokeMember: ok("screen-member"), revokeTeamSession: ok("screen-session") },
        browser: { releaseUserControlHeldBy: (holder) => void log.push(`release-${holder.kind}`) },
        browserView: { revokeTeamSession: ok("view-session") },
        onSessionRevoked: ok("revoked"),
        closeRemoteSession: (sessionId) => void log.push(`close-${sessionId}`),
        refreshPresence: () => void log.push("presence"),
      },
    );
    expect(log).toEqual([
      "close-s1",
      "revoked",
      "screen-session",
      "release-session",
      "view-session",
      "screen-member",
      "release-member",
      "presence",
    ]);
    // Parts that are not there are skipped.
    await applyRustEffects(
      [
        { kind: "revokeRemoteScreenMember", memberId: "m" },
        { kind: "sessionRevoked", sessionId: "s" },
        { kind: "closeRemoteSession", sessionId: "s" },
      ],
      {
        refreshPresence: () => {},
      },
    );
  });
});
