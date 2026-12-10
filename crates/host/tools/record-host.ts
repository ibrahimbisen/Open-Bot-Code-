// biome-ignore-all lint: fixture recorder, run by hand with bun.
// Records the answers of Electron's `host:*` channels (`team-handlers.ts` over `HostService`) for a host in a temporary
// data folder, with a fake account (the same fake as `tests/host.rs`): no network, no Electron app, no Team API start.
// Writes `tests/fixtures/host.json`; `tests/host.rs` (`the_answers_match_the_electron_recording`) replays it. Run:
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/host/tools/record-host.ts
// The random parts of a host (its id, key, fingerprint, owner id) and the clock are written as placeholders.
import { plugin } from "bun";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const handlers = new Map<string, (event: unknown, payload: unknown) => Promise<unknown>>();
const inert = (): unknown =>
  new Proxy(function () {}, {
    get: (_t, key) => (key === "then" ? undefined : key === Symbol.toPrimitive ? () => "" : inert()),
    apply: () => inert(),
    construct: () => inert() as object,
  });
plugin({
  name: "electron-capture",
  setup(build) {
    build.module("electron", () => {
      const exports: Record<string, unknown> = {};
      for (const name of [
        "app", "safeStorage", "BrowserWindow", "webContents", "shell", "dialog", "net", "session", "screen",
        "powerMonitor", "systemPreferences", "desktopCapturer", "clipboard", "nativeImage", "Notification",
        "utilityProcess", "protocol", "Menu", "nativeTheme",
      ])
        exports[name] = inert();
      exports.ipcMain = { handle: (channel: string, listener: never) => handlers.set(channel, listener) };
      exports.default = exports;
      return { loader: "object", exports };
    });
  },
});

const { Effect } = await import("effect");
const { HostService } = await import("../../../src/main/host-service");
const { TeamStore, TEAM_STORE_FILE, LEGACY_TEAM_STORE_FILE } = await import("../../../src/main/team-store");
const { teamIpcHandlers } = await import("../../../src/main/ipc/team-handlers");
const { createRemoteControlPolicyStore } = await import("../../../src/main/remote-control-policy-store");
const { RemoteDesktopLockedAccess } = await import("../../../src/main/remote-desktop-locked-access");
const { sourceText } = await import("@codebot/i18n/source");

const USER = { id: "u1", email: "owner@example.test", name: "Owner", avatarUrl: null };
const SELF_HOSTED_API_URL = "https://api.example.test/";
const OFFICIAL_API_URL = "https://api.codebot.example/";
const INVITE_TOKEN = "tok_abcdefghijklmnopqrstuvwxyz012345";

function signInFirst(): never {
  throw Object.assign(new Error(sourceText("error.auth.signInFirst")), { status: 401, code: "unauthorized" });
}

interface Account {
  signedIn: boolean;
  calls: string[];
  failRegister: boolean;
}

const step = (text: string) => process.stderr.write(`${text}\n`);

async function scenario(signedIn: boolean, apiUrl = SELF_HOSTED_API_URL) {
  step(`scenario ${signedIn} ${apiUrl}`);
  const dir = mkdtempSync(join(tmpdir(), "srv2-host-"));
  const store = new TeamStore(join(dir, TEAM_STORE_FILE), join(dir, LEGACY_TEAM_STORE_FILE));
  await Effect.runPromise(store.initialize());
  step("store ready");
  const account: Account = { signedIn, calls: [], failRegister: false };
  const owner = () => store.listMembers().find((member: { role: string }) => member.role === "owner");
  const host = new HostService({
    appVersion: "1.0.0",
    store,
    agents: inert() as never,
    agentsReady: inert() as never,
    skills: inert() as never,
    sidebarLayout: inert() as never,
    mailbox: inert() as never,
    browser: { releaseUserControlHeldBy: () => {} } as never,
    platform: "darwin",
    unattended: false,
    remoteDesktopRuntimePaths: null,
    lockedScreenAccess: new RemoteDesktopLockedAccess({
      platform: "darwin",
      runtimePaths: null,
      windowsServiceExecutable: null,
      userDataDirectory: dir,
    }),
    remoteControlPolicy: createRemoteControlPolicyStore(join(dir, "codebot-remote-control-policy-v1.json")),
    localDevelopmentHost: false,
    passwordOwner: false,
    remoteControlPlaneUrl: apiUrl,
    getSignedInUser: () => (account.signedIn ? structuredClone(USER) : signInFirst()),
    redeemCentralTicket: () => Effect.succeed(null),
    sendTeamInviteEmail: (input: { email: string; role: string }) =>
      Effect.sync(() => void account.calls.push(`email ${input.email} ${input.role}`)),
    registerRemoteHost: (input: { name: string; automatic?: boolean }) =>
      account.failRegister
        ? Effect.fail({ cause: Object.assign(new Error("The account service is down."), { status: 503, code: "unavailable" }) })
        : Effect.sync(() => void account.calls.push(`register ${input.name} ${input.automatic ?? false}`)),
    handOverRemoteHostKey: () => Effect.succeed("accepted"),
    listRemoteMembers: () =>
      Effect.sync(() => {
        account.calls.push("list members");
        return [
          {
            membershipId: owner()?.id ?? "none",
            email: USER.email,
            name: USER.name,
            avatarUrl: null,
            role: "owner",
            status: "active",
            createdAt: 1_700_000_000_000,
          },
          {
            membershipId: "m2",
            email: "bob@example.test",
            name: "Bob",
            avatarUrl: null,
            chatColor: "blue",
            role: "member",
            status: "active",
            createdAt: 1_700_000_100_000,
          },
        ];
      }),
    updateRemoteMember: (_hostId: string, membershipId: string, role: string, reactivate: boolean) =>
      Effect.sync(() => void account.calls.push(`update member ${membershipId} ${role} ${reactivate}`)),
    removeRemoteMember: (_hostId: string, membershipId: string) =>
      Effect.sync(() => void account.calls.push(`remove member ${membershipId}`)),
    listRemoteInvites: () =>
      Effect.succeed([
        { inviteId: "i1", role: "member", email: null, expiresAt: 1_800_000_000_000, usedAt: null, revokedAt: null, permanent: false, useCount: 0 },
        { inviteId: "i2", role: "admin", email: "x@example.test", expiresAt: 1_800_000_000_000, usedAt: 1_700_000_000_000, revokedAt: null, permanent: true, useCount: 3 },
        { inviteId: "i3", role: "member", email: null, expiresAt: 1_800_000_000_000, usedAt: null, revokedAt: 1_700_000_000_000, permanent: false, useCount: 0 },
      ]),
    createRemoteInvite: (_hostId: string, input: { role: string }) =>
      Effect.sync(() => {
        account.calls.push(`create invite ${input.role}`);
        return { inviteId: "i9", token: INVITE_TOKEN, expiresAt: 1_800_000_000_000, permanent: false, useCount: 0 };
      }),
    revokeRemoteInvite: (inviteId: string) => Effect.sync(() => void account.calls.push(`revoke invite ${inviteId}`)),
    updateRemoteHostAppearance: () => Effect.sync(() => void account.calls.push("appearance")),
    updateRemoteHostLogo: () => Effect.sync(() => void account.calls.push("logo")),
  } as never);
  step("host made");
  if (signedIn) await Effect.runPromise(host.applySignedInAccount(USER) as never);
  step("account applied");
  handlers.clear();
  const groups = teamIpcHandlers({
    host,
    localServers: null,
    ownerTransfers: inert() as never,
    remoteDesktop: inert() as never,
    remoteServers: inert() as never,
    takePendingInvite: () => null,
  });
  for (const [name, bound] of Object.entries(groups.host)) (bound as (channel: string) => void)(`host:${kebab(name)}`);
  return { dir, store, account, host };
}

function kebab(name: string): string {
  return name.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);
}

const ISO = /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z$/;

function normalize(value: unknown, secrets: Array<[string, string]>): unknown {
  if (typeof value === "string") {
    if (ISO.test(value) && !value.startsWith("2023-11-14") && !value.startsWith("2027-01-15")) return "<now>";
    let text = value;
    for (const [secret, name] of secrets) if (secret) text = text.split(secret).join(name);
    return text;
  }
  if (Array.isArray(value)) return value.map((item) => normalize(item, secrets));
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, normalize(item, secrets)]));
  return value;
}

const recording: Record<string, unknown> = {};
const sender = { senderFrame: { url: "codebot-app://app/index.html" } };

async function call(f: Awaited<ReturnType<typeof scenario>>, name: string, channel: string, payload?: unknown) {
  step(name);
  const handler = handlers.get(channel);
  if (!handler) throw new Error(`no handler ${channel}`);
  const identity = f.store.getIdentity();
  const secrets: Array<[string, string]> = identity
    ? [
        [identity.serverId, "<server>"],
        [identity.fingerprint, "<fingerprint>"],
        [identity.publicKey, "<key>"],
        [f.store.listMembers().find((member: { role: string }) => member.role === "owner")?.id ?? "", "<owner>"],
      ]
    : [];
  try {
    const result = await handler(sender, payload);
    const after = f.store.getIdentity();
    const late: Array<[string, string]> = after
      ? [
          [after.serverId, "<server>"],
          [after.fingerprint, "<fingerprint>"],
          [after.publicKey, "<key>"],
          [f.store.listMembers().find((member: { role: string }) => member.role === "owner")?.id ?? "", "<owner>"],
        ]
      : [];
    recording[name] = { ok: normalize(result ?? null, [...secrets, ...late]) };
  } catch (error) {
    const e = error as Error;
    recording[name] = { error: `${e.name}: ${e.message}` };
  }
  recording[`${name} calls`] = f.account.calls.splice(0);
}

{
  const f = await scenario(false);
  await call(f, "out status", "host:get-status");
  await call(f, "out presence", "host:get-presence");
  await call(f, "out sessions", "host:list-sessions");
  await call(f, "out members", "host:list-members");
  await call(f, "out invites", "host:list-invites");
  await call(f, "out policy", "host:get-remote-control-policy");
  await call(f, "out set policy", "host:set-remote-control-policy", { access: "admins", askOnHost: false });
  await call(f, "out policy after", "host:get-remote-control-policy");
  await call(f, "out bad policy", "host:set-remote-control-policy", { access: "all", askOnHost: false });
  await call(f, "out locked", "host:get-locked-screen-access");
  await call(f, "out set locked", "host:set-locked-screen-access", { enabled: true });
  await call(f, "out bad locked", "host:set-locked-screen-access", { enabled: "yes" });
  await call(f, "out stop control", "host:stop-remote-control");
  await call(f, "out recheck", "host:recheck-screen-recording");
  await call(f, "out configure", "host:configure", { serverName: "Studio" });
  await call(f, "out configure bad", "host:configure", { serverName: "" });
  await call(f, "out identity", "host:update-identity", { serverName: "Other" });
  await call(f, "out rotate", "host:rotate-identity-key");
  await call(f, "out start", "host:start");
  await call(f, "out stop", "host:stop");
  await call(f, "out invite", "host:create-invite", { role: "member" });
  await call(f, "out invite bad", "host:create-invite", { role: "owner" });
  await call(f, "out revoke invite bad", "host:revoke-invite", {});
  await call(f, "out remove bad", "host:remove-member", { memberId: 4 });
  await call(f, "out revoke session", "host:revoke-session", "s1");
  await call(f, "out revoke session bad", "host:revoke-session", { sessionId: "s1" });
  await call(f, "out revoke invite", "host:revoke-invite", "i1");
  await call(f, "out remove", "host:remove-member", "m1");
  await call(f, "out update bad", "host:update-member", { memberId: "m1" });
  rmSync(f.dir, { recursive: true, force: true });
}
{
  const f = await scenario(true);
  await call(f, "in configure", "host:configure", { serverName: "Studio" });
  await call(f, "in status", "host:get-status");
  await call(f, "in presence", "host:get-presence");
  await call(f, "in members", "host:list-members");
  await call(f, "in invites", "host:list-invites");
  await call(f, "in invite", "host:create-invite", { role: "member" });
  await call(f, "in invite email", "host:create-invite", { role: "admin", email: "new@example.test" });
  await call(f, "in revoke invite", "host:revoke-invite", "i1");
  await call(f, "in identity bad appearance", "host:update-identity", { serverName: "Studio Two", appearance: { color: "green" } });
  await call(f, "in identity", "host:update-identity", { serverName: "Studio Two" });
  await call(f, "in update owner", "host:update-member", { memberId: f.store.listMembers()[0]?.id, role: "member" });
  await call(f, "in update bob", "host:update-member", { memberId: "m2", role: "admin" });
  await call(f, "in disable bob", "host:update-member", { memberId: "m2", disabled: true });
  await call(f, "in update nobody", "host:update-member", { memberId: "nobody", role: "admin" });
  await call(f, "in remove bob", "host:remove-member", "m2");
  await call(f, "in remove nobody", "host:remove-member", "nobody");
  await call(f, "in revoke session", "host:revoke-session", "s1");
  await call(f, "in rotate", "host:rotate-identity-key");
  await call(f, "in sessions", "host:list-sessions");
  await call(f, "in stop", "host:stop");
  await call(f, "in status after stop", "host:get-status");
  f.account.failRegister = true;
  await call(f, "in identity fails", "host:update-identity", { serverName: "Studio Three" });
  f.account.signedIn = false;
  await call(f, "in identity signed out", "host:update-identity", { serverName: "Studio Four" });
  rmSync(f.dir, { recursive: true, force: true });
}

{
  const f = await scenario(true, OFFICIAL_API_URL);
  await call(f, "official configure", "host:configure", { serverName: "Studio" });
  await call(f, "official invite", "host:create-invite", { role: "member" });
  await call(f, "official invite email", "host:create-invite", { role: "admin", email: "new@example.test" });
  await call(f, "official invite permanent", "host:create-invite", { role: "member", permanent: true });
  rmSync(f.dir, { recursive: true, force: true });
}

const target = join(import.meta.dirname, "..", "tests", "fixtures", "host.json");
writeFileSync(target, `${JSON.stringify(recording, null, 1)}\n`);
process.stdout.write(`${Object.keys(recording).length} entries -> ${target}\n`);
process.exit(0);
