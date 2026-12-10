// biome-ignore-all lint: fixture recorder, run by hand with bun.
// Records `reconcileWebRtcHosts` (`remote-server-host-directory.ts`) over fixed scenarios, for the Rust replay in
// `crates/servers/tests/reconcile_parity.rs`. From the repository root:
//
//   TZ=UTC ~/OBC-Finish/tools/heavy.sh ~/.bun/bin/bun --preload ./crates/servers/tests/ts/srv1b-electron-stub.ts \
//     crates/servers/tests/ts/record-reconcile.ts
//
// Writes `crates/servers/tests/fixtures/reconcile.json`. Pure: no network, no files besides the fixture.
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { reconcileWebRtcHosts } from "../../../../src/main/remote-server-host-directory";
import { fingerprint } from "../../../../src/main/team-store";

const out = resolve(import.meta.dir, "../fixtures/reconcile.json");
const pem = (name: string) => `-----BEGIN PUBLIC KEY-----\n${name}\n-----END PUBLIC KEY-----\n`;
const host = (id: string, extra: Record<string, unknown> = {}) => ({
  hostId: id,
  name: `Host ${id}`,
  logoKey: null,
  devicePublicKey: pem(id),
  keyHandovers: [],
  authEpoch: 1,
  membershipId: `m-${id}`,
  role: "member",
  ...extra,
});
const rtc = (id: string, extra: Record<string, unknown> = {}) => ({
  id,
  name: `Old ${id}`,
  apiUrl: `webrtc://${id}`,
  fingerprint: fingerprint(pem(id)),
  publicKey: pem(id),
  username: "old@example.com",
  encryptedToken: "",
  remoteDesktopAvailable: true,
  logoVersion: null,
  role: "member",
  transport: "webrtc-v2",
  ...extra,
});
const direct = (id: string, extra: Record<string, unknown> = {}) => ({
  id,
  name: `Direct ${id}`,
  apiUrl: `https://${id}.example.com`,
  fingerprint: "fp",
  username: "u",
  encryptedToken: "tok",
  remoteDesktopAvailable: false,
  logoVersion: null,
  role: "member",
  transport: "https-v1",
  ...extra,
});
const base = {
  hosts: [] as any[],
  servers: [] as any[],
  preservedIdentities: [] as any[],
  localHostId: null as string | null,
  hiddenHostIds: [] as string[],
  username: "me@example.com",
  keepOtherTransports: false,
  thisComputerIds: [] as string[],
  connectedIds: [] as string[],
  followedHandovers: [] as string[],
};
const scenarios: { name: string; input: typeof base }[] = [
  ["empty", {}],
  [
    "new host is added with every optional field",
    {
      hosts: [
        host("a", {
          appearance: { shape: "cercle" },
          memberLimit: 5,
          licenseRaisesMemberLimit: true,
          hosted: true,
          restartAvailable: false,
          storageGb: 20,
          paymentRequired: true,
          role: "owner",
          logoKey: "logo-1",
        }),
      ],
    },
  ],
  ["new host without a key", { hosts: [host("a", { devicePublicKey: null })] }],
  [
    "local, hidden and this-computer hosts are not listed",
    {
      hosts: [host("loc"), host("hid"), host("tc"), host("ok")],
      localHostId: "loc",
      hiddenHostIds: ["hid"],
      thisComputerIds: ["tc"],
    },
  ],
  ["removed host is dropped", { hosts: [host("a")], servers: [rtc("a"), rtc("gone")] }],
  [
    "connected host with the same key keeps remote desktop",
    {
      hosts: [host("a")],
      servers: [rtc("a", { remoteDesktopAvailable: true, hostPlatform: "darwin" })],
      connectedIds: ["a"],
    },
  ],
  [
    "disconnected host resets remote desktop and keeps the platform",
    {
      hosts: [host("a")],
      servers: [rtc("a", { remoteDesktopAvailable: true, hostPlatform: "linux" })],
    },
  ],
  [
    "stored appearance kept when connected or when the list has none",
    {
      hosts: [host("a"), host("b", { appearance: { shape: "galet" } }), host("c", { appearance: { shape: "galet" } })],
      servers: [
        rtc("a", { appearance: { shape: "nuage" } }),
        rtc("b", { appearance: { shape: "nuage" } }),
        rtc("c", { appearance: { shape: "nuage" } }),
      ],
      connectedIds: ["c"],
    },
  ],
  [
    "pinned key wins over an advertised new key",
    {
      hosts: [host("a", { devicePublicKey: pem("other") })],
      servers: [rtc("a")],
      connectedIds: ["a"],
    },
  ],
  [
    "followed handover accepts the new key",
    {
      hosts: [host("a", { devicePublicKey: pem("other") })],
      servers: [rtc("a")],
      followedHandovers: ["a"],
    },
  ],
  [
    "pin without key and a different advertised key stays unpinned",
    {
      hosts: [host("a", { devicePublicKey: pem("other") })],
      servers: [rtc("a", { publicKey: undefined })],
    },
  ],
  [
    "pin without key and the same advertised key gets pinned",
    {
      hosts: [host("a")],
      servers: [rtc("a", { publicKey: undefined })],
    },
  ],
  [
    "preserved identity pins an unreadable entry",
    {
      hosts: [host("a"), host("b", { devicePublicKey: pem("b-new") })],
      preservedIdentities: [
        { hostId: "a", publicKey: pem("a"), fingerprint: fingerprint(pem("a")) },
        { hostId: "b", publicKey: null, fingerprint: fingerprint(pem("b")) },
      ],
    },
  ],
  [
    "direct server of another transport is dropped and reported stale",
    {
      hosts: [host("a")],
      servers: [direct("d"), rtc("a")],
    },
  ],
  [
    "direct server is kept in development",
    { hosts: [host("a")], servers: [direct("d"), rtc("a")], keepOtherTransports: true },
  ],
  [
    "direct server on this computer is kept unless listed",
    {
      hosts: [host("listed")],
      servers: [direct("tc"), direct("listed"), rtc("x")],
      thisComputerIds: ["tc", "listed"],
    },
  ],
  [
    "direct server with the id of a listed host is replaced",
    {
      hosts: [host("d")],
      servers: [direct("d")],
      keepOtherTransports: true,
    },
  ],
  [
    "order: kept servers first, new ones after",
    {
      hosts: [host("n1"), host("a"), host("n2")],
      servers: [rtc("a"), direct("d")],
      keepOtherTransports: true,
    },
  ],
  [
    "duplicate hosts in the list",
    { hosts: [host("a", { name: "first" }), host("a", { name: "second" })], servers: [rtc("a")] },
  ],
  ["duplicate new hosts", { hosts: [host("a", { name: "first" }), host("a", { name: "second" })] }],
  ["username is passed through", { hosts: [host("a")], username: "someone@x.io" }],
].map(([name, over]: any) => ({ name, input: { ...base, ...over } }));

const recorded = scenarios.map(({ name, input }) => {
  const result = reconcileWebRtcHosts({
    hosts: input.hosts,
    servers: input.servers,
    preservedIdentities: input.preservedIdentities,
    localHostId: input.localHostId,
    isHiddenHost: (id) => input.hiddenHostIds.includes(id),
    username: input.username,
    keepOtherTransports: input.keepOtherTransports,
    isThisComputer: (id) => input.thisComputerIds.includes(id),
    isConnected: (id) => input.connectedIds.includes(id),
    followedHandovers: new Set(input.followedHandovers),
  });
  return { name, input, output: JSON.parse(JSON.stringify(result)) };
});
writeFileSync(out, `${JSON.stringify({ scenarios: recorded }, null, 2)}\n`);
console.log(`wrote ${recorded.length} scenarios to ${out}`);
