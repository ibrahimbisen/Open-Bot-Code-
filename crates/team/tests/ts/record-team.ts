// Records what the TypeScript Team protocol code answers into crates/team/tests/fixtures/*.json.
// Run: bun crates/team/tests/ts/record-team.ts   (the Rust tests replay the files)
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { agentAccessRank } from "../../../../packages/contracts/src/ipc-agent-access";
import { canAdministerServer } from "../../../../packages/contracts/src/ipc-team-host";
import {
  TEAM_BOOTSTRAP_CAPABILITIES,
  TEAM_CURRENT_CAPABILITIES,
  TEAM_PROTOCOL_V10_BASELINE_CAPABILITIES,
  decodeTeamProtocolSupportExpanded,
  encodeTeamCapabilitiesV10,
  expandTeamCapabilitiesV10,
  isTeamCurrentCapability,
  legacyTeamCapabilities,
  readTeamHostCompatibility,
  teamCapabilitiesForProtocol,
  teamCapabilitiesVisibleToProtocol,
  teamCapabilityHeaders,
  teamCapabilityLists,
  teamWebRtcClientProtocol,
  TEAM_WEB_CLIENT_PROTOCOL,
  TEAM_WEBRTC_CLIENT_PROTOCOL,
  isConversationUnreadRoute,
  isQueueSnapshotRoute,
  isConversationRoute,
  isAgentProfileRoute,
  isAgentAnalyticsRoute,
  isHostAnalyticsRoute,
  isAgentCreateRoute,
  isAgentMessageRoute,
} from "../../../../packages/contracts/src/team-protocol/current";
import {
  TEAM_PROTOCOL_CAPABILITY_LIMITS,
  teamProtocolCapabilityLimit,
} from "../../../../packages/contracts/src/team-protocol/capability-limits";
import {
  TEAM_PROTOCOL_V1_CAPABILITIES,
  decodeTeamProtocolSupportV1,
  highestCommonTeamProtocol,
  teamProtocolUpdateDirection,
} from "../../../../packages/contracts/src/team-protocol/v1";
import { TEAM_PROTOCOL_V3_CAPABILITIES } from "../../../../packages/contracts/src/team-protocol/v3";
import { TEAM_PROTOCOL_V4_CAPABILITIES } from "../../../../packages/contracts/src/team-protocol/v4";
import { TEAM_PROTOCOL_V5_CAPABILITIES } from "../../../../packages/contracts/src/team-protocol/v5";
import { TEAM_PROTOCOL_V6_CAPABILITIES } from "../../../../packages/contracts/src/team-protocol/v6";
import { TEAM_PROTOCOL_V7_CAPABILITIES } from "../../../../packages/contracts/src/team-protocol/v7";
import { TEAM_PROTOCOL_V8_CAPABILITIES } from "../../../../packages/contracts/src/team-protocol/v8";
import {
  TEAM_PROTOCOL_V9_CAPABILITIES,
  decodeTeamProtocolSupportV9,
} from "../../../../packages/contracts/src/team-protocol/v9";
import {
  decodeTeamCapabilitiesV10,
  decodeTeamProtocolSupportV10,
  hasTeamProtocolV10Lists,
  readTeamCapabilitiesV10,
} from "../../../../packages/contracts/src/team-protocol/v10";
import { decodeTeamProtocolSupportProviderAware } from "../../../../packages/contracts/src/team-protocol/provider-aware-codec";
import {
  decodeTeamProtocolV2AuthFrame,
  decodeTeamProtocolV2EventFrame,
  decodeTeamProtocolV2FileChunk,
  decodeTeamProtocolV2FileControlFrame,
  decodeTeamProtocolV2Json,
  decodeTeamProtocolV2RpcFrame,
  encodeTeamProtocolV2FileChunk,
  encodeTeamProtocolV2Frame,
  teamProtocolV2AuthenticationTranscript,
} from "../../../../packages/contracts/src/team-protocol/webrtc-framing";
import { SERVER_AUDIT_CODECS, SERVER_AUDIT_ROUTES } from "../../../../packages/contracts/src/team-protocol/server-audit-v1";
import { agentAccessLevel } from "../../../../src/main/agent-access-store";
import { bearerToken, requestCapabilities, requestCapabilityListsV10, requestProtocol } from "../../../../src/main/team-api/request-helpers";

const out = join(import.meta.dir, "..", "fixtures");
mkdirSync(out, { recursive: true });
const protoDir = join(import.meta.dir, "../../../../packages/contracts/src/team-protocol");

type Result = { ok: unknown } | { err: string };
function run(fn: () => unknown): Result {
  try {
    const value = fn();
    return { ok: value === undefined ? null : JSON.parse(JSON.stringify(value)) };
  } catch (error) {
    return { err: error instanceof Error ? error.message : String(error) };
  }
}
function save(name: string, value: unknown): void {
  writeFileSync(join(out, name), `${JSON.stringify(value, null, 1)}\n`);
  console.log("wrote", name);
}
function hex(bytes: Uint8Array): string {
  return Buffer.from(bytes).toString("hex");
}

// ---------------------------------------------------------------- capabilities
const legacy = new Set(legacyTeamCapabilities([...TEAM_CURRENT_CAPABILITIES]));
const v7 = new Set(teamCapabilitiesForProtocol(7));
const v8 = new Set(teamCapabilitiesForProtocol(8));
const v9 = new Set(TEAM_PROTOCOL_V10_BASELINE_CAPABILITIES);
const bootstrap = new Set(TEAM_BOOTSTRAP_CAPABILITIES);
const registry = TEAM_CURRENT_CAPABILITIES.map((name) => ({
  name,
  since: legacy.has(name) ? 1 : v7.has(name) ? 7 : v8.has(name) ? 8 : v9.has(name) ? 9 : 10,
  bootstrap: bootstrap.has(name),
}));
const protocols = [null, undefined, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 100];
const sample = [...TEAM_CURRENT_CAPABILITIES].filter((_, index) => index % 3 === 0);
const capabilityData = {
  registry,
  limits: TEAM_PROTOCOL_CAPABILITY_LIMITS,
  constants: {
    v1: TEAM_PROTOCOL_V1_CAPABILITIES,
    v3: TEAM_PROTOCOL_V3_CAPABILITIES,
    v4: TEAM_PROTOCOL_V4_CAPABILITIES,
    v5: TEAM_PROTOCOL_V5_CAPABILITIES,
    v6: TEAM_PROTOCOL_V6_CAPABILITIES,
    v7: TEAM_PROTOCOL_V7_CAPABILITIES,
    v8: TEAM_PROTOCOL_V8_CAPABILITIES,
    v9: TEAM_PROTOCOL_V9_CAPABILITIES,
  },
};
// The Rust crate embeds this file (the capability registry is data, not logic).
mkdirSync(join(import.meta.dir, "..", "..", "data"), { recursive: true });
writeFileSync(join(import.meta.dir, "..", "..", "data", "capability-registry.json"), `${JSON.stringify(capabilityData)}\n`);
save("capabilities.json", {
  registry,
  limits: TEAM_PROTOCOL_CAPABILITY_LIMITS,
  limitFor: protocols.map((p) => ({ protocol: p ?? null, undefinedInput: p === undefined, limit: teamProtocolCapabilityLimit(p) })),
  constants: {
    v1: TEAM_PROTOCOL_V1_CAPABILITIES,
    v3: TEAM_PROTOCOL_V3_CAPABILITIES,
    v4: TEAM_PROTOCOL_V4_CAPABILITIES,
    v5: TEAM_PROTOCOL_V5_CAPABILITIES,
    v6: TEAM_PROTOCOL_V6_CAPABILITIES,
    v7: TEAM_PROTOCOL_V7_CAPABILITIES,
    v8: TEAM_PROTOCOL_V8_CAPABILITIES,
    v9: TEAM_PROTOCOL_V9_CAPABILITIES,
  },
  forProtocol: protocols.map((p) => ({
    protocol: p ?? null,
    undefinedInput: p === undefined,
    capabilities: teamCapabilitiesForProtocol(p),
  })),
  visible: [7, 8, 9, 10, 11].map((p) => ({
    protocol: p,
    input: [...sample, "unknown-future-cap", "agent-runtime-snapshots"],
    output: teamCapabilitiesVisibleToProtocol([...sample, "unknown-future-cap", "agent-runtime-snapshots"], p),
  })),
  isCurrent: [...sample.slice(0, 5), "nope", "", "Agent-Runtime"].map((name) => ({ name, value: isTeamCurrentCapability(name) })),
});

// ------------------------------------------------------------- support decode
const goodSupport = { appVersion: "0.74.0", protocol: { minimum: 1, maximum: 10 }, capabilities: ["agent-runtime-snapshots", "browser-control", "browser-control"] };
const supportInputs: unknown[] = [
  goodSupport,
  { ...goodSupport, extra: 1 },
  { appVersion: "x".repeat(64), protocol: { minimum: 3, maximum: 9 }, capabilities: [] },
  { appVersion: "x".repeat(65), protocol: { minimum: 3, maximum: 9 }, capabilities: [] },
  { appVersion: 3, protocol: { minimum: 3, maximum: 9 }, capabilities: [] },
  { protocol: { minimum: 3, maximum: 9 }, capabilities: [] },
  { appVersion: "a", protocol: { minimum: 9, maximum: 3 }, capabilities: [] },
  { appVersion: "a", protocol: { minimum: 0, maximum: 3 }, capabilities: [] },
  { appVersion: "a", protocol: { minimum: 1, maximum: 65535 }, capabilities: [] },
  { appVersion: "a", protocol: { minimum: 1, maximum: 65536 }, capabilities: [] },
  { appVersion: "a", protocol: { minimum: 1.5, maximum: 3 }, capabilities: [] },
  { appVersion: "a", protocol: { minimum: "1", maximum: 3 }, capabilities: [] },
  { appVersion: "a", protocol: { minimum: 1 }, capabilities: [] },
  { appVersion: "a", protocol: null, capabilities: [] },
  { appVersion: "a", protocol: [], capabilities: [] },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 } },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: "x" },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: [1] },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: [""] },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: ["Upper"] },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: ["1abc"] },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: ["a--b"] },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: ["a-"] },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: ["a-1b-c2"] },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: ["a".repeat(64)] },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: ["a".repeat(65)] },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: ["a\n"] },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: Array.from({ length: 64 }, (_, i) => `cap-${i}`) },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: Array.from({ length: 65 }, (_, i) => `cap-${i}`) },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: Array.from({ length: 128 }, (_, i) => `cap-${i}`) },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: Array.from({ length: 129 }, (_, i) => `cap-${i}`) },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: Array.from({ length: 256 }, (_, i) => `cap-${i}`) },
  { appVersion: "a", protocol: { minimum: 1, maximum: 3 }, capabilities: Array.from({ length: 257 }, (_, i) => `cap-${i}`) },
  null,
  [],
  "text",
  7,
  // version 10 lists
  { ...goodSupport, absent: ["mac-apps-limit-v1", "mac-apps-limit-v1"] },
  { ...goodSupport, absent: [] },
  { ...goodSupport, absent: "x" },
  { ...goodSupport, absent: ["Bad"] },
  { ...goodSupport, absent: Array.from({ length: 256 }, (_, i) => `gone-${i}`) },
  { ...goodSupport, absent: Array.from({ length: 257 }, (_, i) => `gone-${i}`) },
  { ...goodSupport, capabilities: ["long-capability-lists-v1", "capability-baseline-v1"], absent: [TEAM_PROTOCOL_V10_BASELINE_CAPABILITIES[0], "future-capability"] },
  { ...goodSupport, capabilities: ["future-capability"], absent: [] },
  { ...goodSupport, absent: undefined },
  JSON.parse(readFileSync(join(protoDir, "fixtures/v10/host-compatibility.json"), "utf8")),
  JSON.parse(readFileSync(join(protoDir, "fixtures/v9/host-compatibility.json"), "utf8")),
  JSON.parse(readFileSync(join(protoDir, "fixtures/v2/host-compatibility.json"), "utf8")),
  JSON.parse(readFileSync(join(protoDir, "fixtures/v1/host-compatibility.json"), "utf8")),
];
// An explicit "absent": undefined cannot be stored in JSON: keep the case, JSON drops the key (TS and Rust see the same text).
const supportCases = supportInputs.map((raw) => {
  const input = raw === undefined ? null : JSON.parse(JSON.stringify(raw));
  return {
    input,
    v1: run(() => decodeTeamProtocolSupportV1(input)),
    providerAware4: run(() => decodeTeamProtocolSupportProviderAware(input)),
    providerAware128: run(() => decodeTeamProtocolSupportProviderAware(input, 128)),
    v9: run(() => decodeTeamProtocolSupportV9(input)),
    v10: run(() => decodeTeamProtocolSupportV10(input)),
    hasV10Lists: hasTeamProtocolV10Lists(input),
    expanded: run(() => decodeTeamProtocolSupportExpanded(input)),
  };
});
save("support.json", supportCases);

const listInputs: [unknown, unknown][] = [
  [[], []],
  [["a-b", "a-b", "c"], ["d", "d"]],
  [["Bad"], []],
  [[], ["Bad"]],
  ["x", []],
  [[], null],
  [null, null],
  [Array.from({ length: 256 }, (_, i) => `c-${i}`), []],
  [Array.from({ length: 257 }, (_, i) => `c-${i}`), []],
  [[], Array.from({ length: 257 }, (_, i) => `c-${i}`)],
];
save("capability-lists.json", {
  read: listInputs.map(([c, a]) => ({ capabilities: c, absent: a, read: run(() => readTeamCapabilitiesV10(c, a)), decode: run(() => decodeTeamCapabilitiesV10(c, a)) })),
  expand: [
    { capabilities: [], absent: [] },
    { capabilities: ["future-capability", "x-y"], absent: [TEAM_PROTOCOL_V10_BASELINE_CAPABILITIES[0], "not-in-baseline"] },
    { capabilities: [TEAM_PROTOCOL_V10_BASELINE_CAPABILITIES[1]], absent: [TEAM_PROTOCOL_V10_BASELINE_CAPABILITIES[1]] },
  ].map((lists) => ({ lists, output: expandTeamCapabilitiesV10(lists) })),
  encode: [
    [],
    [...TEAM_CURRENT_CAPABILITIES],
    [...TEAM_PROTOCOL_V10_BASELINE_CAPABILITIES],
    [...TEAM_CURRENT_CAPABILITIES].slice(0, 10),
    ["long-capability-lists-v1", "future-capability", "future-capability"],
  ].map((capabilities) => ({ capabilities, output: encodeTeamCapabilitiesV10(capabilities) })),
  headers: protocols.flatMap((p) =>
    [[], [...TEAM_CURRENT_CAPABILITIES], [...TEAM_CURRENT_CAPABILITIES].slice(0, 20), [...TEAM_PROTOCOL_V10_BASELINE_CAPABILITIES]].map((capabilities) => ({
      protocol: p ?? null,
      undefinedInput: p === undefined,
      capabilities,
      lists: teamCapabilityLists(p, capabilities),
      headers: teamCapabilityHeaders(p, capabilities),
    })),
  ),
});

// ---------------------------------------------------------------- negotiation
const ranges = [
  [1, 1], [1, 3], [3, 9], [3, 10], [4, 4], [9, 9], [10, 10], [1, 10], [11, 12], [2, 2], [5, 8],
].map(([minimum, maximum]) => ({ minimum, maximum }));
const pairs = ranges.flatMap((local) => ranges.map((remote) => ({ local, remote })));
const hostReads = [
  JSON.parse(readFileSync(join(protoDir, "fixtures/v10/host-compatibility.json"), "utf8")),
  JSON.parse(readFileSync(join(protoDir, "fixtures/v9/host-compatibility.json"), "utf8")),
  { appVersion: "0.1", protocol: { minimum: 3, maximum: 10 }, capabilities: ["browser-control"] },
  { appVersion: "0.1", protocol: { minimum: 3, maximum: 10 }, capabilities: ["browser-control"], absent: ["agent-runtime-snapshots"] },
  { appVersion: "0.1", protocol: { minimum: 10, maximum: 12 }, capabilities: ["browser-control"] },
  { appVersion: "0.1", protocol: { minimum: 11, maximum: 12 }, capabilities: ["browser-control"] },
  { appVersion: "0.1", protocol: { minimum: 1, maximum: 2 }, capabilities: [] },
  { appVersion: "0.1", protocol: { minimum: 1, maximum: 9 }, capabilities: [] },
  { appVersion: "0.1" },
];
const compat: unknown[] = [];
for (const first of hostReads) {
  for (const client of [undefined, TEAM_WEB_CLIENT_PROTOCOL, { minimum: 1, maximum: 2 }]) {
    let reads = 0;
    const second = { appVersion: "0.1", protocol: { minimum: 3, maximum: 10 }, capabilities: ["x-y"], absent: ["agent-runtime-snapshots"] };
    const result = await readTeamHostCompatibility(async () => {
      reads += 1;
      return reads === 1 ? first : second;
    }, client).then(
      (value) => ({ ok: JSON.parse(JSON.stringify(value)) }),
      (error: Error) => ({ err: error.message }),
    );
    compat.push({ first, second, client: client ?? null, reads, result });
  }
}
save("negotiation.json", {
  webrtcClient: TEAM_WEBRTC_CLIENT_PROTOCOL,
  webClient: TEAM_WEB_CLIENT_PROTOCOL,
  pairs: pairs.map((p) => ({
    ...p,
    highest: highestCommonTeamProtocol(p.local, p.remote),
    direction: teamProtocolUpdateDirection(p.local, p.remote),
  })),
  webrtc: ranges.flatMap((host) =>
    [undefined, TEAM_WEB_CLIENT_PROTOCOL, { minimum: 1, maximum: 2 }].map((client) => ({
      host,
      client: client ?? null,
      result: teamWebRtcClientProtocol(host, client),
    })),
  ),
  readCompatibility: compat,
});

// ---------------------------------------------------------------------- routes
const routeSamples = [
  "/v1/agents/a1/conversation/unread", "/v1/agents/a1/queue", "/v1/agents/a1/conversation", "/v1/agents/a1/conversation-page",
  "/v1/agents/profile/generate", "/v1/agents/profile/save", "/v1/agents/profile/other", "/v1/agents/a1/analytics", "/v1/analytics",
  "/v1/agents", "/v1/agents/a1/messages", "/v1/agents/a1/messages?x=1", "/v1/agents/a/b/messages", "/v1/agents//messages",
  "/v1/agents/a1/queue/", "/v1/agents/a1/conversation#frag", "v1/agents", "//evil.example/v1/agents", "/v1/analytics?agentId=1",
];
const routeFns: Record<string, (m: string, p: string) => boolean> = {
  isConversationUnreadRoute, isQueueSnapshotRoute, isConversationRoute, isAgentProfileRoute,
  isAgentAnalyticsRoute, isHostAnalyticsRoute, isAgentCreateRoute, isAgentMessageRoute,
};
save("routes.json", routeSamples.flatMap((path) =>
  ["GET", "POST", "PATCH"].map((method) => ({
    method, path,
    results: Object.fromEntries(Object.entries(routeFns).map(([name, fn]) => [name, fn(method, path)])),
  })),
));

// --------------------------------------------------------------------- framing
const b64 = (n: number) => "A".repeat(n);
const rpcInputs: unknown[] = [
  { version: 2, type: "request", requestId: "req-1", operation: "conversation.send-message", payload: { botId: "b", text: "Hello" } },
  { version: 2, type: "request", requestId: "req-1", operation: "a", payload: null },
  { version: 2, type: "request", requestId: "req:1_A-z", operation: "a0._:/-", payload: [1, 2.5, "x", true, null, { z: 1, a: { "2": 1, "1": 2, b: 3 } }] },
  { version: 2, type: "request", requestId: "req-1", operation: "A", payload: {} },
  { version: 2, type: "request", requestId: "req-1", operation: "-a", payload: {} },
  { version: 2, type: "request", requestId: "req-1", operation: "a".repeat(128), payload: {} },
  { version: 2, type: "request", requestId: "req-1", operation: "a".repeat(129), payload: {} },
  { version: 2, type: "request", requestId: "r".repeat(128), operation: "a", payload: {} },
  { version: 2, type: "request", requestId: "r".repeat(129), operation: "a", payload: {} },
  { version: 2, type: "request", requestId: "", operation: "a", payload: {} },
  { version: 2, type: "request", requestId: "has space", operation: "a", payload: {} },
  { version: 2, type: "request", requestId: "req-1", operation: "a" },
  { version: 3, type: "request", requestId: "req-1", operation: "a", payload: {} },
  { version: "2", type: "request", requestId: "req-1", operation: "a", payload: {} },
  { type: "request", requestId: "req-1", operation: "a", payload: {} },
  { version: 2, type: "request", requestId: "req-1", operation: "a", payload: {}, extra: "dropped" },
  { version: 2, type: "response", requestId: "req-1", result: { ok: true } },
  { version: 2, type: "response", requestId: "req-1", result: null },
  { version: 2, type: "response", requestId: "req-1", result: 1e21 },
  { version: 2, type: "response", requestId: "req-1", result: [0.1, 1e-7, 123456789012345680000, 5e-324, 1.7976931348623157e308, -0.5, 100, 1e300] },
  { version: 2, type: "response", requestId: "req-1", error: { code: "not-found", message: "No", retryable: false } },
  { version: 2, type: "response", requestId: "req-1", error: { code: "not-found", message: "No", retryable: true, status: 404 } },
  { version: 2, type: "response", requestId: "req-1", error: { code: "not-found", message: "No", retryable: true, status: 399 } },
  { version: 2, type: "response", requestId: "req-1", error: { code: "not-found", message: "No", retryable: true, status: 600 } },
  { version: 2, type: "response", requestId: "req-1", error: { code: "not-found", message: "No", retryable: true, status: 500.5 } },
  { version: 2, type: "response", requestId: "req-1", error: { code: "Bad", message: "No", retryable: true } },
  { version: 2, type: "response", requestId: "req-1", error: { code: "ok", message: "", retryable: true } },
  { version: 2, type: "response", requestId: "req-1", error: { code: "ok", message: "m".repeat(512), retryable: true } },
  { version: 2, type: "response", requestId: "req-1", error: { code: "ok", message: "m".repeat(513), retryable: true } },
  { version: 2, type: "response", requestId: "req-1", error: { code: "ok", message: "m", retryable: "no" } },
  { version: 2, type: "response", requestId: "req-1", error: { code: "ok", message: "m", retryable: false, other: 1 } },
  { version: 2, type: "response", requestId: "req-1", result: 1, error: { code: "ok", message: "m", retryable: false } },
  { version: 2, type: "response", requestId: "req-1" },
  { version: 2, type: "other", requestId: "req-1" },
  { version: 2, type: 5, requestId: "req-1" },
  { version: 2, type: "request", requestId: "req-1", operation: "a", payload: { "é": "😀", " ": "\u0000\u001f\"\\/" } },
  { version: 2, type: "request", requestId: "req-1", operation: "a", payload: "\u007f\u0080﻿ " },
  null, [], 5, "str", true,
];
const nested = (depth: number): unknown => (depth === 0 ? 1 : [nested(depth - 1)]);
rpcInputs.push({ version: 2, type: "request", requestId: "req-1", operation: "a", payload: nested(31) });
rpcInputs.push({ version: 2, type: "request", requestId: "req-1", operation: "a", payload: nested(32) });
rpcInputs.push({ version: 2, type: "request", requestId: "req-1", operation: "a", payload: nested(33) });
const bigRpc: { spec: unknown; input: unknown }[] = [
  { spec: { array: 10000 }, input: Array.from({ length: 10000 }, () => 0) },
  { spec: { array: 10001 }, input: Array.from({ length: 10001 }, () => 0) },
  { spec: { object: 10000 }, input: Object.fromEntries(Array.from({ length: 10000 }, (_, i) => [`k${i}`, 0])) },
  { spec: { object: 10001 }, input: Object.fromEntries(Array.from({ length: 10001 }, (_, i) => [`k${i}`, 0])) },
  { spec: { string: "x", n: 1_000_000 }, input: "x".repeat(1_000_000) },
  { spec: { string: "x", n: 2 * 1024 * 1024 }, input: "x".repeat(2 * 1024 * 1024) },
  { spec: { string: "\u00e9", n: 1024 * 1024 - 100 }, input: "\u00e9".repeat(1024 * 1024 - 100) },
  { spec: { string: "\u00e9", n: 1024 * 1024 + 100 }, input: "\u00e9".repeat(1024 * 1024 + 100) },
].map(({ spec, input }) => ({ spec, input: { version: 2, type: "request", requestId: "req-1", operation: "a", payload: input } }));

const authInputs: unknown[] = [
  { version: 2, type: "auth-init", ticket: "t".repeat(8192), clientPublicKey: "k", clientNonce: b64(16), signature: b64(64) },
  { version: 2, type: "auth-init", ticket: "t".repeat(8193), clientPublicKey: "k", clientNonce: b64(16), signature: b64(64) },
  { version: 2, type: "auth-init", ticket: "t", clientPublicKey: "", clientNonce: b64(16), signature: b64(64) },
  { version: 2, type: "auth-init", ticket: "t", clientPublicKey: "k", clientNonce: b64(15), signature: b64(64) },
  { version: 2, type: "auth-init", ticket: "t", clientPublicKey: "k", clientNonce: b64(129), signature: b64(64) },
  { version: 2, type: "auth-init", ticket: "t", clientPublicKey: "k", clientNonce: b64(128), signature: b64(63) },
  { version: 2, type: "auth-init", ticket: "t", clientPublicKey: "k", clientNonce: b64(128), signature: b64(256) },
  { version: 2, type: "auth-init", ticket: "t", clientPublicKey: "k", clientNonce: b64(128), signature: b64(257) },
  { version: 2, type: "auth-init", ticket: "t", clientPublicKey: "k", clientNonce: "a+b/".repeat(5), signature: b64(64) },
  { version: 2, type: "auth-ready", clientNonce: b64(16), hostNonce: b64(16), signature: b64(64) },
  { version: 2, type: "auth-ready", clientNonce: b64(16), hostNonce: b64(16) },
  { version: 2, type: "auth-complete", clientNonce: b64(16), hostNonce: b64(16) },
  { version: 2, type: "auth-confirmed", clientNonce: b64(16), hostNonce: b64(16), signature: "ignored" },
  { version: 2, type: "auth-complete", clientNonce: b64(16) },
  { version: 2, type: "auth-other", clientNonce: b64(16), hostNonce: b64(16) },
  { version: 1, type: "auth-complete", clientNonce: b64(16), hostNonce: b64(16) },
  { type: "auth-complete" },
  [], null, "x",
];

const eventInputs: unknown[] = [
  { version: 2, type: "event", sequence: 1, payload: { type: "x" } },
  { version: 2, type: "event", sequence: 42, payload: { type: "conversation-invalidated", botId: "bot-1", revision: 7 } },
  { version: 2, type: "event", sequence: 0, payload: {} },
  { version: 2, type: "event", sequence: -1, payload: {} },
  { version: 2, type: "event", sequence: 1.5, payload: {} },
  { version: 2, type: "event", sequence: 9007199254740991, payload: {} },
  { version: 2, type: "event", sequence: 9007199254740992, payload: {} },
  { version: 2, type: "event", sequence: "1", payload: {} },
  { version: 2, type: "event", sequence: 1 },
  { version: 2, type: "event-ack", throughSequence: 0 },
  { version: 2, type: "event-ack", throughSequence: 12 },
  { version: 2, type: "event-ack", throughSequence: -1 },
  { version: 2, type: "event-reset", nextSequence: 1 },
  { version: 2, type: "event-reset", nextSequence: 0 },
  { version: 2, type: "event-control", control: { type: "runtime-snapshot-request" } },
  { version: 2, type: "event-control", control: { type: "runtime-snapshot-request", x: 1 } },
  { version: 2, type: "event-control", control: { type: "team-typing", botId: null, typing: true } },
  { version: 2, type: "event-control", control: { type: "team-typing", botId: "b1", typing: false } },
  { version: 2, type: "event-control", control: { type: "team-typing", botId: "b 1", typing: false } },
  { version: 2, type: "event-control", control: { type: "team-typing", typing: false } },
  { version: 2, type: "event-control", control: { type: "team-typing", botId: "b1", typing: "yes" } },
  { version: 2, type: "event-control", control: { type: "team-direct-typing", recipientMemberId: "m1", typing: true } },
  { version: 2, type: "event-control", control: { type: "team-direct-typing", recipientMemberId: "", typing: true } },
  { version: 2, type: "event-control", control: { type: "nope" } },
  { version: 2, type: "event-control", control: "x" },
  { version: 2, type: "event-control" },
  { version: 2, type: "other" },
  { version: 3, type: "event", sequence: 1, payload: {} },
  null, [], 3,
];

const sha = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
const fileInputs: unknown[] = [
  { version: 2, type: "file-open", transferId: "t-1", name: "notes.txt", size: 5, mimeType: "text/plain", sha256: sha },
  { version: 2, type: "file-open", transferId: "t-1", name: "n".repeat(255), size: 0, mimeType: "m".repeat(255), sha256: sha },
  { version: 2, type: "file-open", transferId: "t-1", name: "n".repeat(256), size: 0, mimeType: "m", sha256: sha },
  { version: 2, type: "file-open", transferId: "t-1", name: "", size: 0, mimeType: "m", sha256: sha },
  { version: 2, type: "file-open", transferId: "t-1", name: "n", size: 104857600, mimeType: "m", sha256: sha },
  { version: 2, type: "file-open", transferId: "t-1", name: "n", size: 104857601, mimeType: "m", sha256: sha },
  { version: 2, type: "file-open", transferId: "t-1", name: "n", size: -1, mimeType: "m", sha256: sha },
  { version: 2, type: "file-open", transferId: "t-1", name: "n", size: 1.5, mimeType: "m", sha256: sha },
  { version: 2, type: "file-open", transferId: "t-1", name: "n", size: 1, mimeType: "m", sha256: sha.toUpperCase() },
  { version: 2, type: "file-open", transferId: "t-1", name: "n", size: 1, mimeType: "m", sha256: `${sha}0` },
  { version: 2, type: "file-open", transferId: "t-1", name: "n", size: 1, mimeType: "m", sha256: `${sha.slice(0, 63)}\n` },
  { version: 2, type: "file-open", transferId: "t 1", name: "n", size: 1, mimeType: "m", sha256: sha },
  { version: 2, type: "file-ack", transferId: "t-1", receivedThrough: 0 },
  { version: 2, type: "file-ack", transferId: "t-1", receivedThrough: -1 },
  { version: 2, type: "file-ack", transferId: "t-1" },
  { version: 2, type: "file-complete", transferId: "t-1" },
  { version: 2, type: "file-complete", transferId: "t-1", extra: 1 },
  { version: 2, type: "file-cancel", transferId: "t-1", reason: "user" },
  { version: 2, type: "file-cancel", transferId: "t-1", reason: "" },
  { version: 2, type: "file-cancel", transferId: "t-1", reason: "r".repeat(256) },
  { version: 2, type: "file-cancel", transferId: "t-1", reason: "r".repeat(257) },
  { version: 2, type: "file-other", transferId: "t-1" },
  { version: 2, type: "file-complete" },
  null, [], "x",
];

type Decoder = (value: unknown) => unknown;
const families: [string, unknown[], Decoder][] = [
  ["rpc", rpcInputs, decodeTeamProtocolV2RpcFrame],
  ["auth", authInputs, decodeTeamProtocolV2AuthFrame],
  ["event", eventInputs, decodeTeamProtocolV2EventFrame],
  ["file", fileInputs, decodeTeamProtocolV2FileControlFrame],
];
const decodeCases = families.flatMap(([family, inputs, decode]) =>
  inputs.flatMap((input) => {
    const text = JSON.stringify(input);
    const cases = [{ family, mode: "value", input, result: run(() => decode(input)) }];
    // The same value as a JSON string (the way the data channel carries it).
    if (text !== undefined) cases.push({ family, mode: "text", input: text as never, result: run(() => decode(text)) });
    return cases;
  }),
);
// Hand-written text frames: bad JSON, whitespace, duplicate keys, key order, big numbers.
const textFrames = [
  "", "{", "null", "[]", "5", '"x"', " {\"version\":2,\"type\":\"event-ack\",\"throughSequence\":3} ",
  '{"throughSequence":3,"type":"event-ack","version":2}',
  '{"version":2,"type":"event-ack","throughSequence":3,"throughSequence":4}',
  '{"version":2,"type":"event-ack","throughSequence":3e0}',
  '{"version":2,"type":"event-ack","throughSequence":3.0}',
  '{"version":2.0,"type":"event-ack","throughSequence":3}',
  '{"version":2,"type":"event-ack","throughSequence":9007199254740993}',
  '{"version":2,"type":"event","sequence":1,"payload":{"__proto__":{"x":1},"b":1,"a":2,"10":1,"9":2,"01":3,"-1":4,"4294967294":5,"4294967295":6}}',
  '{"version":2,"type":"event","sequence":1,"payload":{"a":1e400}}',
  '{"version":2,"type":"event","sequence":1,"payload":{"a":-0}}',
  '{"version":2,"type":"event","sequence":1,"payload":{"a":0.1e1,"b":1E2,"c":1.0,"d":12345678901234567890,"e":0.000001,"f":0.0000001,"g":1e21,"h":1e20}}',
  '{"version":2,"type":"event","sequence":1,"payload":"\\ud83d\\ude00 \\u00e9 \\u0001 \\n \\t \\\\ \\" / \\u2028"}',
];
for (const text of textFrames) for (const [family, , decode] of families) decodeCases.push({ family, mode: "text", input: text as never, result: run(() => decode(text)) });
const okOnly = (r: Result): Result => ("ok" in r ? { ok: true } : r);
const bigDecode = bigRpc.flatMap(({ spec, input }) => [
  { spec, mode: "value", result: okOnly(run(() => decodeTeamProtocolV2RpcFrame(input))) },
  { spec, mode: "text", result: okOnly(run(() => decodeTeamProtocolV2RpcFrame(JSON.stringify(input)))) },
]);
save("framing-decode.json", { cases: decodeCases, big: bigDecode });

const encodeCases = [...rpcInputs, ...authInputs, ...eventInputs, ...fileInputs].map((input) => ({
  input,
  result: run(() => encodeTeamProtocolV2Frame(input as never)),
}));
const bigEncode = bigRpc.map(({ spec, input }) => ({ spec, result: okOnly(run(() => encodeTeamProtocolV2Frame(input as never))) }));
save("framing-encode.json", { cases: encodeCases, big: bigEncode });

const jsonCases = [
  null, true, 1, "x", [], {}, [1, [2, [3]]], { a: [{ b: null }] }, nested(32), nested(33), 1e21, "é",
].map((input) => ({ input, result: run(() => decodeTeamProtocolV2Json(input)) }));
save("framing-json.json", jsonCases);

const transcriptInputs = [
  { hostId: "h", sessionId: "s", ticket: "t", clientPublicKey: "k", clientNonce: "cn", clientFingerprint: "cf", hostFingerprint: "hf" },
  { hostId: "h", sessionId: "s", ticket: "t", clientPublicKey: "k", clientNonce: "cn", hostNonce: "hn", clientFingerprint: "cf", hostFingerprint: "hf" },
  { hostId: "h\"\\\né ", sessionId: "s", ticket: "t", clientPublicKey: "k", clientNonce: "cn", hostNonce: "", clientFingerprint: "cf", hostFingerprint: "hf😀" },
];
const transcripts = transcriptInputs.map((input) => ({ input, output: teamProtocolV2AuthenticationTranscript(input) }));

const chunkOk = [
  { transferId: "t", offset: 0, bytes: [1] },
  { transferId: "transfer-1", offset: 12345, bytes: Array.from({ length: 100 }, (_, i) => i) },
  { transferId: "t".repeat(128), offset: 9007199254740991, bytes: [255, 0, 1] },
  { transferId: "t", offset: 0, bytes: { seq: 65536 - 11 } },
  { transferId: "t", offset: 0, bytes: { fill: 7, n: 65536 - 10 } },
  { transferId: "", offset: 0, bytes: [1] },
  { transferId: "t t", offset: 0, bytes: [1] },
  { transferId: "t", offset: -1, bytes: [1] },
  { transferId: "t", offset: 1.5, bytes: [1] },
  { transferId: "t", offset: 9007199254740992, bytes: [1] },
  { transferId: "t", offset: 0, bytes: [] },
  { transferId: "t".repeat(129), offset: 0, bytes: [1] },
];
const bytesOf = (b: unknown): number[] =>
  Array.isArray(b) ? b : "seq" in (b as object) ? Array.from({ length: (b as { seq: number }).seq }, (_, i) => i % 251) : Array.from({ length: (b as { n: number }).n }, () => (b as { fill: number }).fill);
const chunkEncode = chunkOk.flatMap((chunk) =>
  [undefined, 20, 12, 11, 100000].map((limit) => ({
    chunk,
    limit: limit ?? null,
    result: run(() => {
      const bytes = encodeTeamProtocolV2FileChunk({ ...chunk, bytes: new Uint8Array(bytesOf(chunk.bytes)) }, limit);
      return bytes.byteLength > 1000 ? { len: bytes.byteLength, sha: createHash("sha256").update(bytes).digest("hex") } : hex(bytes);
    }),
  })),
);
const chunkDecodeHex = [
  "02017400000000000000000a",
  "0201740000000000000000" + "00",
  "03017400000000000000000a",
  "0200" + "00000000000000000a" + "01",
  "020174" + "00000000000000" + "0a",
  "02017400000000000000000a".slice(0, 20),
  "0201740000200000000000000a",
  "0201740000000000000000" + "ff".repeat(70000), "gen:max-ok", "gen:max-plus-one",
  "02027474" + "0000000000000001" + "aabb",
  "0201ff" + "0000000000000001" + "aabb",
  "0201c3" + "0000000000000001" + "aabb",
  "020174" + "ffffffffffffffff" + "01",
  "020174" + "0020000000000000" + "01",
  "020174" + "001fffffffffffff" + "01",
  "",
  "02",
  "0201740000000000000000",
  "02017400000000000000000a0b0c",
];
const chunkHex = (h: string) => {
  if (h === "gen:max-ok") return "020174" + "0000000000000000" + "ab".repeat(65536 - 11);
  if (h === "gen:max-plus-one") return "020174" + "0000000000000000" + "ab".repeat(65536 - 10);
  return h;
};
const chunkDecode = chunkDecodeHex.map((h) => ({
  hex: h.length > 1000 ? `len:${h.length}` : h,
  result: run(() => {
    const chunk = decodeTeamProtocolV2FileChunk(new Uint8Array(Buffer.from(chunkHex(h), "hex")));
    return { transferId: chunk.transferId, offset: chunk.offset, bytes: chunk.bytes.byteLength > 100 ? { len: chunk.bytes.byteLength } : hex(chunk.bytes) };
  }),
}));
save("framing-binary.json", { transcripts, chunkEncode, chunkDecode });

// ------------------------------------------------------------------------ auth
const tokenInputs = [
  undefined, "", "Bearer ", `Bearer ${"a".repeat(19)}`, `Bearer ${"a".repeat(20)}`, `Bearer ${"A-z_0".repeat(100)}`,
  `Bearer ${"a".repeat(512)}`, `Bearer ${"a".repeat(513)}`, `bearer ${"a".repeat(30)}`, `Bearer  ${"a".repeat(30)}`,
  `Bearer ${"a".repeat(30)} `, `Bearer ${"a".repeat(30)}\n`, `Bearer ${"a".repeat(29)}=`, `Bearer ${"a".repeat(29)}.`,
  `Basic ${"a".repeat(30)}`, `Bearer ${"a".repeat(30)}Bearer ${"a".repeat(30)}`, `Bearer ${"é".repeat(30)}`,
];
const hashInputs = ["", "abc", "a".repeat(40), "é😀", "token_with-dash"];
const levelsStates: unknown[] = [
  "closed",
  { revision: 1, everyone: {}, roles: [] },
  { revision: 1, everyone: { a1: "view", a2: "chat", a3: "manage", a4: "none" }, roles: [] },
  {
    revision: 2,
    everyone: { a1: "view" },
    roles: [
      { id: "r1", name: "R1", agents: { a1: "chat", a2: "manage" }, memberIds: ["m1"] },
      { id: "r2", name: "R2", agents: { a1: "view", a3: "chat" }, memberIds: ["m1", "m2"] },
    ],
    owners: { a9: "m1", a1: "m3" },
  },
];
const members = [
  { id: "m1", role: "member" }, { id: "m2", role: "member" }, { id: "m3", role: "member" },
  { id: "o", role: "owner" }, { id: "ad", role: "admin" },
];
const levels = (levelsStates as never[]).flatMap((state) =>
  members.flatMap((member) =>
    ["a1", "a2", "a3", "a4", "a9", "zz"].map((agentId) => ({
      state, member, agentId, level: agentAccessLevel(state, member as never, agentId),
    })),
  ),
);
const roles = [null, undefined, "owner", "admin", "member", "other"];
save("auth.json", {
  bearer: tokenInputs.map((value) => ({ header: value ?? null, token: bearerToken(value) })),
  hash: hashInputs.map((token) => ({ token, hash: createHash("sha256").update(token).digest("base64url") })),
  levels,
  canAdminister: roles.map((role) => ({ role: role ?? null, undefinedInput: role === undefined, value: canAdministerServer(role as never) })),
  rank: ["none", "view", "chat", "manage"].map((level) => ({ level, rank: agentAccessRank(level as never) })),
});

// ------------------------------------------------------------------ audit codec
const auditCodec = SERVER_AUDIT_CODECS.get(SERVER_AUDIT_ROUTES.read);
if (!auditCodec) throw new Error("audit codec missing");
const nm = { id: "m1", name: "Ann" };
const auditResponses: [number, unknown][] = [
  [200, { entries: [] }],
  [200, { entries: [{ id: "e1", at: "2026-01-01T00:00:00.000Z", actor: nm, change: { kind: "member-joined", member: nm, role: "admin" } }] }],
  [200, { entries: [{ id: "e2", at: "t", actor: null, change: { kind: "member-role", member: nm, from: "admin", to: "member", extra: 1 } }] }],
  [200, { entries: [{ id: "e3", at: "t", actor: null, change: { kind: "role-renamed", roleId: "r1", from: "a", to: "b" } }] }],
  [200, { entries: [{ id: "e4", at: "t", actor: nm, change: { kind: "role-member", role: nm, member: nm, added: true } }] }],
  [200, { entries: [{ id: "e5", at: "t", actor: nm, change: { kind: "agent-level", role: null, agent: nm, from: "none", to: "manage" } }] }],
  [200, { entries: [{ id: "e6", at: "t", actor: nm, change: { kind: "role-created", role: nm } }, { id: "e7", at: "t", actor: nm, change: { kind: "role-deleted", role: nm } }, { id: "e8", at: "t", actor: nm, change: { kind: "member-removed", member: nm } }] }],
  [200, { entries: [{ id: "e9", at: "t", actor: nm, change: { kind: "future-kind", anything: 1 } }] }],
  [200, { entries: [{ id: "e9", at: "t", actor: nm, change: { kind: "" } }] }],
  [200, { entries: [{ id: "e9", at: "t", actor: nm, change: { kind: "k".repeat(65) } }] }],
  [200, { entries: [{ id: "e9", at: "t", actor: nm, change: { kind: "member-joined", member: nm, role: "owner" } }] }],
  [200, { entries: [{ id: "", at: "t", actor: nm, change: { kind: "x" } }] }],
  [200, { entries: [{ id: "e", at: "t".repeat(41), actor: nm, change: { kind: "x" } }] }],
  [200, { entries: [{ id: "e", at: "t", actor: { id: "m", name: "n".repeat(201) }, change: { kind: "x" } }] }],
  [200, { entries: Array.from({ length: 500 }, (_, i) => ({ id: `e${i}`, at: "t", actor: null, change: { kind: "x" } })) }],
  [200, { entries: Array.from({ length: 501 }, (_, i) => ({ id: `e${i}`, at: "t", actor: null, change: { kind: "x" } })) }],
  [200, {}],
  [200, null],
  [200, { entries: "x" }],
  [403, { error: "Administrator access is required." }],
  [400, { error: "x", code: "c" }],
  [400, { error: "x", code: "c".repeat(129) }],
  [500, { error: 5 }],
  [500, { nothing: 1 }],
];
save("audit-codec.json", {
  request: [{}, { a: 1 }, null, [], "x"].map((input) => ({ input, result: run(() => auditCodec.request(input)) })),
  response: auditResponses.map(([status, input]) => ({ status, input, result: run(() => auditCodec.response(status, input)) })),
});

// ------------------------------------------------------- request header reading
const v10Base = [...TEAM_PROTOCOL_V10_BASELINE_CAPABILITIES];
const capHeaderValues: (string | string[] | undefined)[] = [
  undefined, "", "agent-runtime-snapshots", "agent-runtime-snapshots, browser-control ,browser-control", "unknown-thing,browser-control",
  [...TEAM_CURRENT_CAPABILITIES].slice(0, 63).join(","), [...TEAM_CURRENT_CAPABILITIES].slice(0, 64).join(","), [...TEAM_CURRENT_CAPABILITIES].slice(0, 65).join(","),
  [...TEAM_CURRENT_CAPABILITIES].slice(0, 128).join(","), [...TEAM_CURRENT_CAPABILITIES].slice(0, 129).join(","),
  [...TEAM_CURRENT_CAPABILITIES].join(","), "x".repeat(4096), "x".repeat(4097), "x".repeat(8192), "x".repeat(8193),
  ["agent-runtime-snapshots", "browser-control"], "Bad Cap,browser-control", ",", "a,,b",
  v10Base.slice(0, 5).join(","),
];
const protocolHeaderValues: (string | string[] | undefined)[] = [
  undefined, "", "1", "2", "3", "7", "8", "9", "10", "11", "abc", "1e1", "0x10", "0b11", "0o7", " 7 ", "7.5", "-3", "0", "9007199254740993",
  "9007199254740991", "10,9", ["10", "9"], "Infinity", "+9", "09", "1_0", "\t9", "\u0663",
];
const headerCases: unknown[] = [];
const absentValues = [undefined, "", "agent-runtime-snapshots", v10Base.slice(0, 3).join(","), "x".repeat(8193), "Bad"];
let headerIndex = 0;
for (const proto of protocolHeaderValues) {
  for (const caps of capHeaderValues) {
    for (const absent of [absentValues[headerIndex++ % absentValues.length]]) {
      const headers: Record<string, unknown> = {};
      if (proto !== undefined) headers["codebot-protocol-version"] = proto;
      if (caps !== undefined) headers["codebot-capabilities"] = caps;
      if (absent !== undefined) headers["codebot-absent-capabilities"] = absent;
      headerCases.push({
        headers,
        protocol: requestProtocol({ headers } as never),
        capabilities: [...requestCapabilities({ headers } as never)],
        listsV10: requestCapabilityListsV10({ headers } as never),
      });
    }
  }
}
save("request-headers.json", headerCases);
