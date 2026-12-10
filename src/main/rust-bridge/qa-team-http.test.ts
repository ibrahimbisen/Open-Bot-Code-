// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test reads JSON replies and passes small fakes.
// biome-ignore-all lint/suspicious/noExplicitAny: replies are JSON of any shape on purpose.
// biome-ignore-all lint/plugin: the test compares replies as JSON of any shape.
// QA (QA-WT): the Team HTTP API with CODEBOT_RUST_TEAM off and on, through the real `TeamApiServer` over HTTP. Two
// servers start from the same team file (one copy each); the off server answers in TypeScript, the on server hands the
// routes the Rust host serves (`team:host.handle` in a real codebot-core) to Rust, as the app does. Every request runs on
// both, and status, headers and body must be the same once values that differ by nature (new tokens and ids, times)
// are replaced by names. Runs twice: without the control plane callbacks (Rust makes the member changes itself) and
// with them, as the app passes them (Rust hands those requests back to TypeScript).
import { existsSync, writeFileSync } from "node:fs";
import { copyFile, mkdtemp, rm } from "node:fs/promises";
import { type IncomingHttpHeaders, request } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { runCauseEffect } from "../../backend/effect-boundary";
import { TeamApiServer } from "../team-api-server";
import { TeamStore } from "../team-store";
import { RustBridgeClient } from "./client";

const shared = vi.hoisted(() => ({ client: undefined as unknown }));
// The server finds the core connection with `getRustBridge()` of src/main/rust-bridge/index.ts, as in the app.
vi.mock("./index", () => ({ getRustBridge: () => shared.client }));

const target = process.env.CARGO_TARGET_DIR ?? "";
const core = join(target, "debug", process.platform === "win32" ? "codebot-core.exe" : "codebot-core");
const built = target !== "" && existsSync(core);
const PASSWORD = "a long enough password";
const NEW_PASSWORD = "another long password";
const V = { "codebot-protocol-version": "10", "codebot-app-version": "1.0.0" };

type Ctx = Record<string, string>;
type Headers = Record<string, string | string[]>;
interface Req {
  method: string;
  path: string;
  headers?: Headers;
  body?: string | Buffer;
  /** Ctx key of the session token to send as `Authorization: Bearer`. */
  as?: string;
}
interface Step {
  name: string;
  req?: (ctx: Ctx) => Req;
  /** Reads values for later steps from the reply body. */
  capture?: (body: any, ctx: Ctx) => void;
  /** Changes the store directly (on both servers alike) before the request. */
  setup?: (store: TeamStore, ctx: Ctx) => Promise<void>;
  /** An accepted difference (see the QA doc): the error text each side must give, with the same status and headers. */
  accepted?: { off: string; on: string };
  /** A body over the limit: the 413 answer and a closed connection count as one outcome. */
  tooLarge?: boolean;
}

const json = (value: unknown) => JSON.stringify(value);
const get =
  (path: string, as?: string, headers: Headers = V) =>
  (): Req => ({ method: "GET", path, headers, ...(as ? { as } : {}) });
const post =
  (path: string, body: unknown, as?: string, headers: Headers = V) =>
  (): Req => ({
    method: "POST",
    path,
    headers: { "content-type": "application/json", ...headers },
    body: typeof body === "string" || Buffer.isBuffer(body) ? body : json(body),
    ...(as ? { as } : {}),
  });
const send =
  (method: string, path: (ctx: Ctx) => string, as: string, body?: unknown) =>
  (ctx: Ctx): Req => ({
    method,
    path: path(ctx),
    headers: body === undefined ? V : { ...V, "content-type": "application/json" },
    ...(body === undefined ? {} : { body: typeof body === "string" ? body : json(body) }),
    as,
  });
/** Makes a member in the store (an invitation and its use), keeping its token and id in ctx. */
const member = (username: string) => async (store: TeamStore, ctx: Ctx) => {
  const invite = await runCauseEffect(store.createInvite("member"));
  const joined = await runCauseEffect(store.acceptInvite(invite.token, username, PASSWORD));
  ctx[`${username}:token`] = joined.sessionToken;
  ctx[`${username}:id`] = joined.member.id;
};
const deep = (depth: number) => `${"[".repeat(depth)}${"]".repeat(depth)}`;
const EMOJI = "\u{1F600}";

function steps(tag: string): Step[] {
  return [
    // Public stage: compatibility, identity and the protocol check.
    { name: "compatibility without headers", req: get("/v1/compatibility", undefined, {}) },
    { name: "compatibility v10", req: get("/v1/compatibility") },
    { name: "compatibility v8", req: get("/v1/compatibility", undefined, { ...V, "codebot-protocol-version": "8" }) },
    { name: "compatibility POST", req: post("/v1/compatibility", {}) },
    { name: "identity without headers", req: get("/v1/identity", undefined, {}) },
    { name: "identity v10", req: get("/v1/identity") },
    { name: "identity with challenge", req: get("/v1/identity?challenge=hello-world") },
    { name: "identity with an empty challenge", req: get("/v1/identity?challenge=") },
    { name: "identity with two challenges", req: get("/v1/identity?challenge=a+b%20c&challenge=d") },
    { name: "identity with a unicode challenge", req: get("/v1/identity?challenge=%E2%80%A8%F0%9F%98%80") },
    { name: "identity with a bad escape in the query", req: get("/v1/identity?challenge=%ZZ") },
    ...["0", "1", "7", "8", "9", "11", "99", "abc", " 10 ", "10, 9", "9, 10", "1e1", "0x0a", "-10", "10.0", ""].map(
      (version): Step => ({
        name: `identity protocol ${JSON.stringify(version)}`,
        req: get("/v1/identity", undefined, { ...V, "codebot-protocol-version": version }),
      }),
    ),
    {
      name: "identity with two protocol headers",
      req: get("/v1/identity", undefined, { ...V, "codebot-protocol-version": ["", "10"] }),
    },
    { name: "identity without app version", req: get("/v1/identity", undefined, { "codebot-protocol-version": "10" }) },
    {
      name: "identity app version 0.0.1",
      req: get("/v1/identity", undefined, { ...V, "codebot-app-version": "0.0.1" }),
    },
    { name: "identity app version junk", req: get("/v1/identity", undefined, { ...V, "codebot-app-version": "x.y" }) },
    { name: "identity POST", req: post("/v1/identity", {}) },
    { name: "identity HEAD", req: () => ({ method: "HEAD", path: "/v1/identity", headers: V }) },
    ...[
      "/v1/./identity",
      "/v1/x/../identity",
      "/v1//identity",
      "/v1/identity/",
      "/V1/identity",
      "/v1/%69dentity",
      "/v1/identity%2F",
      "//other.example/v1/identity",
      "http://other.example/v1/identity",
      "/v1/identity?",
    ].map((path): Step => ({ name: `identity at ${path}`, req: get(path) })),
    { name: "unknown route without a session", req: get("/v1/nope") },
    // Invitation preview and join without a valid invitation.
    { name: "preview without token", req: post("/v1/invitations/preview", {}) },
    { name: "preview unknown token", req: post("/v1/invitations/preview", { inviteToken: "not-a-real-token" }) },
    { name: "preview token of the wrong type", req: post("/v1/invitations/preview", { inviteToken: 12 }) },
    { name: "preview token too long", req: post("/v1/invitations/preview", { inviteToken: "t".repeat(513) }) },
    { name: "preview body not JSON", req: post("/v1/invitations/preview", "not json") },
    { name: "preview body an array", req: post("/v1/invitations/preview", "[]") },
    { name: "preview body empty", req: post("/v1/invitations/preview", "") },
    { name: "join empty", req: post("/v1/join", {}) },
    {
      name: "join unknown invitation",
      req: post("/v1/join", { inviteToken: "nope", username: "new.one", password: PASSWORD }),
    },
    // Sign in: validation, wrong passwords, body limits and JSON edge cases.
    { name: "login empty", req: post("/v1/auth/login", {}) },
    { name: "login body not JSON", req: post("/v1/auth/login", "{") },
    { name: "login body null", req: post("/v1/auth/login", "null") },
    { name: "login body with a BOM", req: post("/v1/auth/login", `\uFEFF${json({ username: "a.b", password: "x" })}`) },
    { name: "login username not a string", req: post("/v1/auth/login", { username: 1, password: "x" }) },
    { name: "login username blank", req: post("/v1/auth/login", { username: " \t ", password: "x" }) },
    { name: "login username too long", req: post("/v1/auth/login", { username: "u".repeat(65), password: "x" }) },
    { name: "login username 32 emoji", req: post("/v1/auth/login", { username: EMOJI.repeat(32), password: "x" }) },
    { name: "login username 33 emoji", req: post("/v1/auth/login", { username: EMOJI.repeat(33), password: "x" }) },
    {
      name: "login password 128 emoji",
      req: post("/v1/auth/login", { username: "pw.a", password: EMOJI.repeat(128) }),
    },
    {
      name: "login password 129 emoji",
      req: post("/v1/auth/login", { username: "pw.b", password: EMOJI.repeat(129) }),
    },
    {
      name: "login password too long",
      req: post("/v1/auth/login", { username: "owner.one", password: "p".repeat(257) }),
    },
    { name: "login unknown user", req: post("/v1/auth/login", { username: "nobody.here", password: PASSWORD }) },
    {
      // Both paths answer with the same TS code (`readBodyWithin`, then 413), whose early return destroys the request:
      // the 413 arrives only when the whole body was in already, which the extra round trip to Rust makes likelier.
      name: "login body too large",
      req: post("/v1/auth/login", json({ username: "x", password: "y".repeat(2_000_000) })),
      tooLarge: true,
    },
    {
      name: "login body with invalid UTF-8",
      req: post(
        "/v1/auth/login",
        Buffer.concat([Buffer.from('{"username":"utf.'), Buffer.from([0xff]), Buffer.from('","password":"x"}')]),
      ),
    },
    {
      name: "login username with a lone surrogate escape",
      req: post("/v1/auth/login", '{"username":"lone.\\ud800","password":"x"}'),
    },
    { name: "login password 1e400", req: post("/v1/auth/login", '{"username":"num.one","password":1e400}') },
    {
      // Accepted: serde_json stops at 128 levels (its guard against stack overflow); JSON.parse reads any depth. Only a
      // body no client writes, and Rust refuses it before it counts a sign-in try.
      name: "login with a deep extra field",
      req: post("/v1/auth/login", `{"username":"deep.one","password":"x","extra":${deep(200)}}`),
      accepted: { off: "The username or password is incorrect.", on: "A valid JSON object is required." },
    },
    {
      // serde_json refuses a number beyond the f64 range; JSON.parse gives Infinity, which the TS request codec refuses
      // in any field (every value must be finite JSON), so both answer alike.
      name: "login with 1e400 in an extra field",
      req: post("/v1/auth/login", '{"username":"num.two","password":"x","extra":1e400}'),
    },
    {
      name: "login with a duplicate key",
      req: post("/v1/auth/login", '{"username":"dup.one","username":"dup.two","password":"x"}'),
    },
    {
      name: "login as text/plain",
      req: post("/v1/auth/login", { username: "plain.one", password: "x" }, undefined, {
        ...V,
        "content-type": "text/plain",
      }),
    },
    { name: "login account without ticket", req: post("/v1/auth/account", {}) },
    { name: "join account without ticket", req: post("/v1/join/account", {}) },
    ...Array.from(
      { length: 7 },
      (_, attempt): Step => ({
        name: `login wrong password ${attempt + 1}`,
        req: post("/v1/auth/login", { username: `rate.${tag}`, password: `wrong ${attempt}` }),
      }),
    ),
    {
      name: "login a rate limited name in capitals",
      req: post("/v1/auth/login", { username: ` RATE.${tag.toUpperCase()} `, password: "wrong" }),
    },
    // Unicode around the user name: the `trim` and `toLowerCase` rules of JavaScript. A host has at most 3 active
    // members, so each one is made (in the store) for its sign-in and removed after it.
    ...(
      [
        ["BOM before", "uni.bom", "\uFEFFuni.bom"],
        ["NEL before", "uni.nel", "\u0085uni.nel"],
        ["LS after", "uni.ls", "uni.ls\u2028"],
        ["NBSP and ideographic space", "uni.nbsp", "\u00A0uni.nbsp\u3000"],
        ["zero width space", "uni.zwsp", "uni.zwsp\u200B"],
        ["capitals", "uni.upper", "UNI.UPPER"],
        ["Mongolian vowel separator", "uni.mvs", "\u180Euni.mvs"],
      ] as const
    ).flatMap(([name, stored, username]): Step[] => [
      {
        name: `login with ${name}`,
        setup: member(stored),
        req: post("/v1/auth/login", { username, password: PASSWORD }),
      },
      {
        name: `remove ${stored} (in the store)`,
        setup: (store, ctx) => runCauseEffect(store.removeMember(ctx[`${stored}:id`] ?? "")),
      },
    ]),
    {
      name: "login owner (spaces and capitals)",
      req: post("/v1/auth/login", { username: "  Owner.One  ", password: PASSWORD }),
      capture: (body, ctx) => {
        ctx.owner = body.sessionToken;
        ctx.ownerId = body.member?.id;
      },
    },
    // Member stage as the owner.
    { name: "me", req: get("/v1/me", "owner") },
    { name: "me with protocol 8", req: get("/v1/me", "owner", { ...V, "codebot-protocol-version": "8" }) },
    { name: "me with protocol 7", req: get("/v1/me", "owner", { ...V, "codebot-protocol-version": "7" }) },
    { name: "me without headers", req: get("/v1/me", "owner", {}) },
    { name: "members", req: get("/v1/team/members", "owner") },
    { name: "sessions", req: get("/v1/team/sessions", "owner") },
    { name: "invites (none)", req: get("/v1/team/invites", "owner") },
    { name: "presence", req: get("/v1/team/presence", "owner") },
    { name: "logo (none)", req: get("/v1/team/logo", "owner") },
    { name: "logo with a version", req: get("/v1/team/logo?v=abc", "owner") },
    { name: "events over HTTP", req: get("/v1/events", "owner") },
    { name: "remote mac", req: get("/v1/host/remote-mac", "owner") },
    { name: "remote desktop access", req: get("/v1/host/remote-desktop-access", "owner") },
    { name: "create invite", req: post("/v1/team/invites", { role: "member" }, "owner") },
    { name: "create invite owner role", req: post("/v1/team/invites", { role: "owner" }, "owner") },
    { name: "create invite without role", req: post("/v1/team/invites", {}, "owner") },
    { name: "create invite long role", req: post("/v1/team/invites", { role: "r".repeat(600) }, "owner") },
    {
      name: "create invite permanent not boolean",
      req: post("/v1/team/invites", { role: "member", permanent: "yes" }, "owner"),
    },
    { name: "create invite email a number", req: post("/v1/team/invites", { role: "member", email: 5 }, "owner") },
    { name: "create invite email empty", req: post("/v1/team/invites", { role: "admin", email: "" }, "owner") },
    { name: "create invite email blank", req: post("/v1/team/invites", { role: "admin", email: "  " }, "owner") },
    { name: "create invite email null", req: post("/v1/team/invites", { role: "admin", email: null }, "owner") },
    {
      name: "create invite email too long",
      req: post("/v1/team/invites", { role: "member", email: `${"e".repeat(400)}@example.com` }, "owner"),
    },
    {
      name: "create invite permanent with email",
      req: post("/v1/team/invites", { role: "admin", email: "Friend@Example.com", permanent: true }, "owner"),
    },
    {
      name: "invites (three made in the store)",
      setup: async (store, ctx) => {
        const first = await runCauseEffect(store.createInvite("member"));
        const second = await runCauseEffect(store.createInvite("admin", "friend@example.com"));
        // A permanent link has no email address (the store refuses both).
        await runCauseEffect(store.createInvite("member", undefined, { permanent: true }));
        ctx.invite = first.token;
        ctx.inviteId = first.id;
        ctx.invite2Id = second.id;
      },
      req: get("/v1/team/invites", "owner"),
    },
    { name: "preview a real invitation", req: (ctx) => post("/v1/invitations/preview", { inviteToken: ctx.invite })() },
    {
      name: "join with a short password",
      req: (ctx) => post("/v1/join", { inviteToken: ctx.invite, username: "friend.short", password: "short" })(),
    },
    {
      name: "join with a bad user name",
      req: (ctx) => post("/v1/join", { inviteToken: ctx.invite, username: "Friend One", password: PASSWORD })(),
    },
    {
      name: "join",
      req: (ctx) => post("/v1/join", { inviteToken: ctx.invite, username: "friend.one", password: PASSWORD })(),
      capture: (body, ctx) => {
        ctx.friend = body.sessionToken;
        ctx.friendId = body.member?.id;
      },
    },
    {
      name: "join again with the used invitation",
      req: (ctx) => post("/v1/join", { inviteToken: ctx.invite, username: "friend.used", password: PASSWORD })(),
    },
    {
      name: "join with a taken user name",
      setup: async (store, ctx) => {
        ctx.invite3 = (await runCauseEffect(store.createInvite("member"))).token;
      },
      req: (ctx) => post("/v1/join", { inviteToken: ctx.invite3, username: "friend.one", password: PASSWORD })(),
    },
    { name: "me as friend", req: get("/v1/me", "friend") },
    { name: "members as friend", req: get("/v1/team/members", "friend") },
    { name: "sessions as friend", req: get("/v1/team/sessions", "friend") },
    { name: "invites as friend", req: get("/v1/team/invites", "friend") },
    { name: "create invite as friend", req: post("/v1/team/invites", { role: "member" }, "friend") },
    { name: "change a member as friend", req: send("PATCH", (ctx) => `/v1/team/members/${ctx.ownerId}`, "friend", {}) },
    { name: "delete a member as friend", req: send("DELETE", (ctx) => `/v1/team/members/${ctx.ownerId}`, "friend") },
    {
      name: "sessions after join",
      req: get("/v1/team/sessions", "owner"),
      capture: (body, ctx) => {
        const list: Array<{ id: string; memberId: string }> = Array.isArray(body)
          ? body
          : Array.isArray(body?.sessions)
            ? body.sessions
            : [];
        ctx.friendSessionId = list.find((session) => session.memberId === ctx.friendId)?.id ?? "";
      },
    },
    ...(
      [
        ["make friend admin", (ctx: Ctx) => `/v1/team/members/${ctx.friendId}`, { role: "admin" }],
        ["make friend owner", (ctx: Ctx) => `/v1/team/members/${ctx.friendId}`, { role: "owner" }],
        ["role null", (ctx: Ctx) => `/v1/team/members/${ctx.friendId}`, { role: null }],
        ["role empty", (ctx: Ctx) => `/v1/team/members/${ctx.friendId}`, { role: "" }],
        ["disable with a string", (ctx: Ctx) => `/v1/team/members/${ctx.friendId}`, { disabled: "yes" }],
        ["disable null", (ctx: Ctx) => `/v1/team/members/${ctx.friendId}`, { disabled: null }],
        ["empty change", (ctx: Ctx) => `/v1/team/members/${ctx.friendId}`, {}],
        ["change with a body not JSON", (ctx: Ctx) => `/v1/team/members/${ctx.friendId}`, "nope"],
        ["change the owner", (ctx: Ctx) => `/v1/team/members/${ctx.ownerId}`, { role: "member" }],
        ["disable the owner", (ctx: Ctx) => `/v1/team/members/${ctx.ownerId}`, { disabled: true }],
        ["change an unknown member", () => "/v1/team/members/unknown-member", { role: "member" }],
        ["change a member id with a bad escape", () => "/v1/team/members/%ZZ", { role: "member" }],
        ["change a member id with an encoded surrogate", () => "/v1/team/members/%ED%A0%80", { role: "member" }],
        ["change a member id with an encoded slash", () => "/v1/team/members/a%2Fb", { role: "member" }],
        ["change a member id of 32 emoji", () => `/v1/team/members/${"%F0%9F%98%80".repeat(32)}`, { role: "member" }],
        ["change a member id of 257 letters", () => `/v1/team/members/${"m".repeat(257)}`, { role: "member" }],
        ["change at a trailing slash", (ctx: Ctx) => `/v1/team/members/${ctx.friendId}/`, { role: "member" }],
        ["change with an empty id", () => "/v1/team/members/", { role: "member" }],
        ["make friend member again", (ctx: Ctx) => `/v1/team/members/${ctx.friendId}`, { role: "member" }],
      ] as const
    ).map(([name, path, body]): Step => ({ name, req: send("PATCH", path, "owner", body) })),
    { name: "revoke an invitation", req: send("DELETE", (ctx) => `/v1/team/invites/${ctx.invite2Id}`, "owner") },
    { name: "revoke it again", req: send("DELETE", (ctx) => `/v1/team/invites/${ctx.invite2Id}`, "owner") },
    { name: "revoke an invitation with a bad escape", req: send("DELETE", () => "/v1/team/invites/%E0%A4%A", "owner") },
    { name: "revoke an unknown session", req: send("DELETE", () => "/v1/team/sessions/nope", "owner") },
    {
      name: "revoke a session with an overlong escape",
      req: send("DELETE", () => "/v1/team/sessions/%C0%80", "owner"),
    },
    {
      name: "revoke the friend's session",
      req: send("DELETE", (ctx) => `/v1/team/sessions/${ctx.friendSessionId}`, "owner"),
    },
    { name: "me with the revoked session", req: get("/v1/me", "friend") },
    {
      name: "login friend",
      req: post("/v1/auth/login", { username: "friend.one", password: PASSWORD }),
      capture: (body, ctx) => {
        ctx.friend = body.sessionToken;
      },
    },
    {
      name: "change password, wrong current",
      req: post("/v1/auth/password", { currentPassword: "nope nope nope", newPassword: NEW_PASSWORD }, "friend"),
    },
    {
      name: "change password, short new",
      req: post("/v1/auth/password", { currentPassword: PASSWORD, newPassword: "short" }, "friend"),
    },
    { name: "change password, missing field", req: post("/v1/auth/password", { currentPassword: PASSWORD }, "friend") },
    {
      name: "change password, new too long",
      req: post("/v1/auth/password", { currentPassword: PASSWORD, newPassword: "n".repeat(257) }, "friend"),
    },
    {
      name: "change password",
      req: post("/v1/auth/password", { currentPassword: PASSWORD, newPassword: NEW_PASSWORD }, "friend"),
    },
    { name: "me after the password change", req: get("/v1/me", "friend") },
    {
      name: "login friend with the new password",
      req: post("/v1/auth/login", { username: "friend.one", password: NEW_PASSWORD }),
      capture: (body, ctx) => {
        ctx.friend = body.sessionToken;
      },
    },
    // A second friend, made in the store: disabled, enabled, removed.
    {
      name: "disable friend.two",
      setup: member("friend.two"),
      req: send("PATCH", (ctx) => `/v1/team/members/${ctx["friend.two:id"]}`, "owner", { disabled: true }),
    },
    { name: "me as disabled friend.two", req: get("/v1/me", "friend.two:token") },
    {
      name: "login as disabled friend.two",
      req: post("/v1/auth/login", { username: "friend.two", password: PASSWORD }),
    },
    {
      name: "enable friend.two",
      req: send("PATCH", (ctx) => `/v1/team/members/${ctx["friend.two:id"]}`, "owner", { disabled: false }),
    },
    {
      name: "login friend.two",
      req: post("/v1/auth/login", { username: "friend.two", password: PASSWORD }),
      capture: (body, ctx) => {
        ctx["friend.two:token"] = body.sessionToken;
      },
    },
    { name: "delete friend.two", req: send("DELETE", (ctx) => `/v1/team/members/${ctx["friend.two:id"]}`, "owner") },
    {
      name: "delete friend.two again",
      req: send("DELETE", (ctx) => `/v1/team/members/${ctx["friend.two:id"]}`, "owner"),
    },
    { name: "me as deleted friend.two", req: get("/v1/me", "friend.two:token") },
    { name: "delete the owner", req: send("DELETE", (ctx) => `/v1/team/members/${ctx.ownerId}`, "owner") },
    { name: "leave as owner", req: post("/v1/team/leave", {}, "owner") },
    { name: "leave as friend", req: post("/v1/team/leave", {}, "friend") },
    { name: "me after leaving", req: get("/v1/me", "friend") },
    { name: "members after leaving", req: get("/v1/team/members", "owner") },
    { name: "sessions after leaving", req: get("/v1/team/sessions", "owner") },
    { name: "invites after leaving", req: get("/v1/team/invites", "owner") },
    // The Authorization header in other forms.
    ...(
      [
        ["lower-case scheme", (t: string) => `bearer ${t}`],
        ["upper-case scheme", (t: string) => `BEARER ${t}`],
        ["two spaces", (t: string) => `Bearer  ${t}`],
        ["a tab", (t: string) => `Bearer\t${t}`],
        ["trailing space", (t: string) => `Bearer ${t} `],
        ["no scheme", (t: string) => t],
        ["basic scheme", (t: string) => `Basic ${t}`],
        ["only the scheme", () => "Bearer"],
        ["very long token", () => `Bearer ${"a".repeat(600)}`],
        ["two tokens", (t: string) => `Bearer ${t}, Bearer other`],
      ] as const
    ).map(
      ([name, header]): Step => ({
        name: `authorization: ${name}`,
        req: (ctx) => ({ method: "GET", path: "/v1/me", headers: { ...V, authorization: header(ctx.owner ?? "") } }),
      }),
    ),
    { name: "unknown member route", req: get("/v1/team/nothing", "owner") },
    { name: "members with PUT", req: () => ({ method: "PUT", path: "/v1/team/members", headers: V, as: "owner" }) },
    { name: "members at a trailing slash", req: get("/v1/team/members/", "owner") },
    { name: "logout", req: post("/v1/auth/logout", {}, "owner") },
    { name: "me after logout", req: get("/v1/me", "owner") },
    { name: "logout again", req: post("/v1/auth/logout", {}, "owner") },
  ];
}

const TOO_LARGE = "Request body is too large.";
const DROPPED_HEADERS = new Set(["date", "connection", "keep-alive", "content-length", "transfer-encoding"]);
const TIME = /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z$/u;
const TOKEN = /^[A-Za-z0-9+/_.=-]{16,}$/u;

/**
 * Times become `<time>`; the side's own ids and tokens (ctx) become `<key>` in any text; other long random-looking
 * values become `<idN>` in order of first appearance.
 */
function normalizer(ctx: Ctx) {
  const seen = new Map<string, string>();
  const norm = (value: unknown): unknown => {
    if (typeof value === "string") {
      if (TIME.test(value)) return "<time>";
      let text = value;
      const known = Object.entries(ctx)
        .filter(([, item]) => typeof item === "string" && item.length >= 8)
        .sort((a, b) => b[1].length - a[1].length);
      for (const [key, item] of known) text = text.split(item).join(`<${key}>`);
      if (text !== value) return text;
      if (TOKEN.test(value) && (/\d/u.test(value) || (/[a-z]/u.test(value) && /[A-Z]/u.test(value)))) {
        if (!seen.has(value)) seen.set(value, `<id${seen.size}>`);
        return seen.get(value);
      }
      return value;
    }
    if (Array.isArray(value)) return value.map(norm);
    if (value && typeof value === "object")
      return Object.fromEntries(Object.entries(value).map(([key, entry]) => [key, norm(entry)]));
    return value;
  };
  return norm;
}

interface Side {
  server: TeamApiServer;
  store: TeamStore;
  port: number;
  ctx: Ctx;
  norm: (value: unknown) => unknown;
  rust: boolean;
}

type Reply = { status: number; headers: IncomingHttpHeaders; body: unknown } | { error: string };

/** One request on its own connection, with the path and headers exactly as given (no URL clean-up). */
function exchange(port: number, req: Req): Promise<Reply> {
  return new Promise((resolve) => {
    let settled = false;
    const finish = (reply: Reply) => {
      if (settled) return;
      settled = true;
      resolve(reply);
    };
    const headers: Headers = { ...(req.headers ?? {}) };
    if (req.body !== undefined) headers["content-length"] = String(Buffer.byteLength(req.body));
    const options = { host: "127.0.0.1", port, method: req.method, path: req.path, headers, agent: false };
    const outgoing = request(options, (response) => {
      const chunks: Buffer[] = [];
      response.on("data", (chunk: Buffer) => chunks.push(chunk));
      const done = () => {
        const text = Buffer.concat(chunks).toString("utf8");
        let body: unknown = text;
        try {
          body = text === "" ? "" : JSON.parse(text);
        } catch {}
        finish({ status: response.statusCode ?? 0, headers: response.headers, body });
      };
      response.on("end", done);
      response.on("error", done);
    });
    // A reply can still come after a write error (the server answered before it read the whole body). Which socket
    // error comes (EPIPE, ECONNRESET) depends on timing, so it is not compared.
    outgoing.on("error", () => setTimeout(() => finish({ error: "the connection closed" }), 200));
    outgoing.end(req.body);
  });
}

async function call(side: Side, req: Req) {
  if (side.rust) process.env.CODEBOT_RUST_TEAM = "1";
  else delete process.env.CODEBOT_RUST_TEAM;
  const headers: Headers = { ...(req.headers ?? {}) };
  if (req.as) headers.authorization = `Bearer ${side.ctx[req.as] ?? ""}`;
  const reply = await exchange(side.port, { ...req, headers });
  if ("error" in reply) return reply;
  const kept = Object.entries(reply.headers)
    .filter(([name]) => !DROPPED_HEADERS.has(name))
    .map(([name, value]) => [name, name === "retry-after" ? "<seconds>" : value]);
  return { status: reply.status, headers: Object.fromEntries(kept), body: reply.body };
}

const VARIANTS = [
  ["without the control plane callbacks", false],
  ["with the control plane callbacks", true],
] as const;

describe.skipIf(!built || process.platform === "win32")("QA Team HTTP: CODEBOT_RUST_TEAM off vs on", () => {
  afterAll(() => {
    delete process.env.CODEBOT_RUST_TEAM;
  });

  describe.each(VARIANTS)("%s", (variant, callbacks) => {
    let dir = "";
    let client: RustBridgeClient | undefined;
    const sides: Side[] = [];

    beforeAll(async () => {
      // A core process of its own: the sign-in limit of the Rust host lives as long as the process, like the TS one
      // lives as long as its server.
      client = new RustBridgeClient({ command: core });
      await client.start();
      shared.client = client;
      dir = await mkdtemp(join(tmpdir(), "qa-team-http-"));
      const first = join(dir, "off.json");
      const seed = new TeamStore(first);
      await runCauseEffect(seed.initialize());
      await runCauseEffect(seed.configure("Acme Team Server", "owner.one", PASSWORD));
      await copyFile(first, join(dir, "on.json"));
      const fake = (named: Record<string, unknown>) =>
        new Proxy(named, {
          get: (target, key) =>
            typeof key === "symbol" || key === "then" ? undefined : key in target ? target[key] : () => undefined,
        });
      for (const rust of [false, true]) {
        const store = rust ? new TeamStore(join(dir, "on.json")) : seed;
        if (rust) await runCauseEffect(store.initialize());
        const server = new TeamApiServer({
          appVersion: "1.2.3",
          store,
          agents: fake({ listAgents: () => [], newAgentProvider: () => null, on: () => {}, off: () => {} }) as any,
          mailbox: fake({}) as any,
          browser: fake({ listTabs: () => [], releaseUserControlHeldBy: () => {} }) as any,
          ...(callbacks
            ? {
                // What `HostService.createInvite` gives: an `InviteSummary` (a link in place of the token; a fixed
                // one here, so both servers answer the same text).
                createInvite: ((input: { role: "admin" | "member"; email?: string; permanent?: boolean }) =>
                  store.createInvite(input.role, input.email, { permanent: input.permanent }).pipe(
                    Effect.map(({ token: _token, ...invite }) => ({
                      ...invite,
                      usedAt: null,
                      inviteUrl: "https://invite.example/join",
                    })),
                  )) as any,
                updateMember: ((input: { memberId: string; role?: "admin" | "member"; disabled?: boolean }) =>
                  store.updateMember(input.memberId, {
                    ...(input.role === undefined ? {} : { role: input.role }),
                    ...(input.disabled === undefined ? {} : { disabled: input.disabled }),
                  })) as any,
                removeMember: ((memberId: string) => store.removeMember(memberId)) as any,
              }
            : {}),
        });
        if (rust) process.env.CODEBOT_RUST_TEAM = "1";
        else delete process.env.CODEBOT_RUST_TEAM;
        const port = await Effect.runPromise(server.start());
        const ctx: Ctx = {};
        sides.push({ server, store, port, ctx, norm: normalizer(ctx), rust });
      }
    }, 60_000);

    afterAll(async () => {
      for (const side of sides) await Effect.runPromise(side.server.stop()).catch(() => undefined);
      await client?.stop();
      await rm(dir, { recursive: true, force: true });
    });

    it("answers every request the same way", async () => {
      const rows: unknown[] = [];
      const differences: unknown[] = [];
      try {
        for (const step of steps(callbacks ? "cb" : "bare")) {
          const replies: unknown[] = [];
          for (const side of sides) {
            await step.setup?.(side.store, side.ctx);
            if (!step.req) continue;
            const reply = await call(side, step.req(side.ctx));
            if ("body" in reply) step.capture?.(reply.body, side.ctx);
            const refused =
              step.tooLarge &&
              ("error" in reply || (reply.status === 413 && json(reply.body) === json({ error: TOO_LARGE })));
            replies.push(refused ? `413 "${TOO_LARGE}" or a closed connection` : side.norm(reply));
          }
          const [off, on] = replies;
          rows.push({ step: step.name, off, on });
          const same = step.accepted
            ? json(off) === json(on).replace(json(step.accepted.on), json(step.accepted.off)) &&
              json(off).includes(json(step.accepted.off))
            : json(off) === json(on);
          if (!same) differences.push({ step: step.name, off, on });
        }
      } finally {
        // Also when a step throws: the rows so far show where it stopped.
        const out = process.env.QA_TEAM_HTTP_OUT;
        if (out) writeFileSync(`${out}.${callbacks ? "cb" : "bare"}.json`, JSON.stringify(rows, null, 1));
      }
      expect(differences, variant).toEqual([]);
    }, 180_000);
  });
});
