// Records the main-process helpers of `@codebot/team-client` that `codebot_team::client` ports:
// retry-operation-id, ice-diagnostics, sync-profile, remote-recovery (the parts main uses) and host-key-handover.
// Writes crates/team/tests/fixtures/client.json and the text table crates/team/data/client-texts.json.
// Run: bun crates/team/tests/ts/record-client.ts
import { generateKeyPairSync, sign } from "node:crypto";
import { join } from "node:path";
import { Cause, Effect, Exit } from "effect";
import { type HostKeyHandover, hostKeyHandoverStatement } from "../../../../packages/contracts/src/host-key-handover";
import type { ExportInstanceInput } from "../../../../packages/contracts/src/ipc-instance-transfer";
import { type SourceMessages, sourceText } from "../../../../packages/i18n/src/index";
import { source } from "../../../../packages/i18n/src/messages/en/source";
import {
  followHostKeyHandovers,
  hostKeyChangedAt,
  remoteHostFingerprint,
} from "../../../../packages/team-client/src/host-key-handover";
import {
  iceCandidateRoute,
  iceServerErrorDetail,
  knownIceCandidateRoute,
} from "../../../../packages/team-client/src/ice-diagnostics";
import {
  isSafeConnectionError,
  remoteWorkspaceReadTimeout,
  startRemoteRequestDeadline,
} from "../../../../packages/team-client/src/remote-recovery";
import { retryOperationIds } from "../../../../packages/team-client/src/retry-operation-id";
import {
  installRemoteSyncProfileSink,
  type RemoteRequestRecord,
  routeTemplate,
  startRemoteRequest,
} from "../../../../packages/team-client/src/sync-profile";
import {
  decodeInstanceTransferExportState,
  fullCopyExportBody,
} from "../../../../packages/team-client/src/team-api-requests";
import { verifyHostKeySignature } from "../../../../src/main/remote-server-host-directory";

// --- the text table of remote-recovery (`isSafeConnectionError`) ---
const recoverySource = await Bun.file(
  join(import.meta.dir, "../../../../packages/team-client/src/remote-recovery.ts"),
).text();
const safeBlock = recoverySource.slice(
  recoverySource.indexOf("const SAFE_CONNECTION_ERRORS"),
  recoverySource.indexOf("const NUMBER_MARK"),
);
const safeKeys = [...safeBlock.matchAll(/"(error\.[A-Za-z.]+)"/gu)].map((match) => match[1] ?? "");
const NUMBER_MARK = "\u0000";
const numberTexts = [
  sourceText("error.remote.signalRateLimited", { seconds: NUMBER_MARK }),
  sourceText("error.remote.hostRefused", { status: NUMBER_MARK }),
  sourceText("error.remote.requestFailedStatus", { status: NUMBER_MARK }),
].map((text) => {
  const [before = "", after = ""] = text.split(NUMBER_MARK);
  return [before, after];
});
function isSourceKey(key: string): key is keyof SourceMessages {
  return Object.hasOwn(source, key);
}
const texts = {
  safe: safeKeys.map((key) => {
    if (!isSourceKey(key)) throw new Error(`${key} is not in the catalog`);
    return sourceText(key);
  }),
  safeNumber: numberTexts,
};

// --- retry-operation-id: Date.now is a fake clock ---
let clock = 1_000_000;
const realNow = Date.now;
Date.now = () => clock;
const retryScenarios = [
  [
    { request: { a: 1 }, fail: true, advance: 1000 },
    { request: { a: 1 }, fail: false, advance: 1000 },
    { request: { a: 1 }, fail: false, advance: 0 },
  ],
  [
    { request: { a: 1 }, fail: true, advance: 600_000 },
    { request: { a: 1 }, fail: false, advance: 0 },
  ],
  [
    { request: { a: 1 }, fail: true, advance: 599_999 },
    { request: { a: 1 }, fail: true, advance: 10 },
    { request: { a: 1 }, fail: false, advance: 0 },
  ],
  [
    { request: { a: 1 }, fail: true, advance: 0 },
    { request: { a: 2 }, fail: false, advance: 0 },
    { request: { a: 1 }, fail: false, advance: 0 },
  ],
  [
    { request: ["x", null, 1.5], fail: true, advance: 5 },
    { request: ["x", null, 1.5], fail: true, advance: 5 },
    { request: ["x", null, 1.5], fail: false, advance: 5 },
    { request: "text", fail: true, advance: 5 },
    { request: "text", fail: false, advance: 5 },
  ],
].map((steps) => {
  let made = 0;
  const next = retryOperationIds(() => `id-${++made}`);
  return steps.map((step) => {
    const operation = next(step.request);
    if (step.fail) operation.failed();
    clock += step.advance;
    return { ...step, id: operation.id };
  });
});
Date.now = realNow;

// --- ice-diagnostics ---
const iceErrors = [
  ["stun:stun.codebot.example:3478", 701, "STUN host lookup received error."],
  ["turn:turn.codebot.example:3478?transport=udp", 701, "Address 10.0.0.12 failed from 192.168.1.4"],
  ["turns:relay.example.com:5349?transport=tcp", 600, "fe80::1ff:fe23:4567:890a timed out"],
  ["TURN:EU.CODEBOT.EXAMPLE", 401, "  Unauthorized  "],
  ["stun:codebot.example", 0, ""],
  ["stun:evilcodebot.example:19302", 701, "x"],
  ["https://codebot.example", 701, "no"],
  ["stun:host_name:1", 701, "bad"],
  ["turn:a.b:123456", 1, "port"],
  ["turn:a.b:1?transport=quic", 1, "transport"],
  ["stun:a.b", 701, "y".repeat(200)],
  ["stun:a.b", 701, "[2001:db8::1]:3478 and 1.2.3.4 and 999.999.999.999 and ::"],
  ["stun:a.b", 701, "abc:def:0123 then dead:beef"],
  ["stun:a.b", -1, "   "],
] as const;
const ice = iceErrors.map(([url, code, text]) => ({ url, code, text, detail: iceServerErrorDetail(url, code, text) }));
const candidates = [
  null,
  undefined,
  {},
  { candidateType: "host", protocol: "udp" },
  { candidateType: "relay", protocol: "udp", relayProtocol: "tls" },
  { candidateType: "relay", protocol: "tcp" },
  { candidateType: "srflx", relayProtocol: "tcp" },
];
const routes = candidates.flatMap((local) =>
  candidates.map((remote) => ({
    local: local ?? null,
    remote: remote ?? null,
    route: iceCandidateRoute(local, remote),
  })),
);
const knownRoutes = [
  undefined,
  "",
  "host/udp -> relay/tls",
  "unknown/unknown -> unknown/unknown",
  "Host/udp -> relay/tls",
  "host/udp->relay/tls",
  "abcdefghi/udp -> a/b",
  "a/b -> c/d ",
  "a/b -> c/d\n",
].map((route) => ({ route: route ?? null, known: knownIceCandidateRoute(route) }));

// --- sync-profile ---
const templatePaths = [
  "/v1/agents",
  "/v1/agents/abc123/conversation",
  "/v1/agents/Agent_1/queue?after=5&limit=10",
  "/v1/files/x?=1&a=2&B-c=3&&d",
  "/v10/workflows/run-now",
  "/v1/agents/abc?",
  "",
  "/",
  "//double//",
  "relative/path/ok",
  "/v1/a1/b-/c--d/-e",
  "/v1/x?id=1&id=2&ünï=3",
  "/v1/x?a=1?b=2",
];
const templates = templatePaths.map((path) => ({ path, template: routeTemplate(path) }));

const performanceClock = { value: 50 };
Object.defineProperty(globalThis.performance, "now", { value: () => performanceClock.value, configurable: true });
const records: RemoteRequestRecord[] = [];
let started = 0;
installRemoteSyncProfileSink({ started: () => started++, push: (record) => records.push(record) });
const referenced = Object.assign(new Error("timed out"), { reference: "transport/timeout" });
const profileSteps = [
  { op: "start", name: "a", method: "GET", path: "/v1/agents/x1/queue?after=1", frame: "frame-é", transport: "webrtc" },
  { op: "advance", by: 5 },
  { op: "start", name: "b", method: "POST", path: "/v1/agents", frame: "x".repeat(10), transport: "http" },
  { op: "responded", name: "a", response: "réponse" },
  { op: "advance", by: 3 },
  { op: "responded", name: "b", response: 4096 },
  { op: "end", name: "a", exit: "success" },
  { op: "end", name: "a", exit: "failure" },
  { op: "start", name: "c", method: "GET", path: "/v1/compatibility", frame: "", transport: "webrtc" },
  { op: "advance", by: 2 },
  { op: "end", name: "b", exit: "failure" },
  { op: "end", name: "c", exit: "interrupt" },
  { op: "start", name: "d", method: "PUT", path: "/v1/x/9", frame: "{}", transport: "webrtc" },
  { op: "end", name: "d", exit: "referenced" },
] as const;
const open = new Map<string, ReturnType<typeof startRemoteRequest>>();
for (const step of profileSteps) {
  if (step.op === "advance") performanceClock.value += step.by;
  else if (step.op === "start")
    open.set(step.name, startRemoteRequest(step.method, step.path, step.frame, step.transport));
  else if (step.op === "responded") open.get(step.name)?.responded(step.response);
  else {
    const exit =
      step.exit === "success"
        ? Exit.succeed(1)
        : step.exit === "interrupt"
          ? Exit.failCause(Cause.interrupt())
          : Exit.fail(step.exit === "referenced" ? referenced : new Error("boom"));
    open.get(step.name)?.end(exit);
  }
}
installRemoteSyncProfileSink(null);
const timeOrigin = performance.timeOrigin;
const profile = {
  steps: profileSteps,
  started,
  noSink: startRemoteRequest("GET", "/v1/agents", "") === null,
  records: records.map((record) => ({
    ...record,
    startedAt: record.startedAt - timeOrigin,
    respondedAt: record.respondedAt === null ? null : record.respondedAt - timeOrigin,
    endedAt: record.endedAt - timeOrigin,
  })),
};

// --- remote-recovery ---
const safeMessages = [
  ...texts.safe,
  ...texts.safe.map((text) => `${text} `),
  ...numberTexts.flatMap(([before, after]) => [
    `${before}7${after}`,
    `${before}123456${after}`,
    `${before}1234567${after}`,
    `${before}${after}`,
    `${before}-1${after}`,
    `${before}1.5${after}`,
    `${before}٣${after}`,
  ]),
  "",
  "Could not complete this connection step.",
  "random failure",
];
const safe = safeMessages.map((message) => ({ message, safe: isSafeConnectionError(message) }));
const readTimeouts = [
  ["POST", "/v1/sidebar-folders"],
  ["POST", "/v1/sidebar-folders?x=1"],
  ["GET", "/v1/sidebar-folders"],
  ["GET", "/v1/compatibility"],
  ["GET", "/v1/compatibility?x"],
  ["GET", "/v1/agents"],
  ["GET", "/v1/agents/status"],
  ["GET", "/v1/agents/models"],
  ["GET", "/v1/sidebar-layout"],
  ["GET", "/v1/browser/tabs"],
  ["GET", "/v1/agents/conversation-reads"],
  ["GET", "/v1/agents/a1/conversation"],
  ["GET", "/v1/agents/a1/conversation-page?before=3"],
  ["GET", "/v1/agents/a1/queue"],
  ["GET", "/v1/agents/a/b/queue"],
  ["GET", "/v1/agents//queue"],
  ["GET", "/v1/agents/a1/conversations"],
  ["PUT", "/v1/agents"],
  ["get", "/v1/agents"],
  ["GET", ""],
].map(([method = "", path = ""]) => ({ method, path, timeout: remoteWorkspaceReadTimeout(method, path) ?? null }));

// startRemoteRequestDeadline with a fake clock and fake timers: each scenario lists answer times; the clock jumps
// to each timer and the events (`expire`, `rearm` with its delay) are recorded.
const realSetTimeout = globalThis.setTimeout;
const deadlineScenarios = [
  { timeout: 15_000, answers: [] },
  { timeout: 15_000, answers: [10_000] },
  { timeout: 15_000, answers: [10_000, 20_000, 34_000, 47_000, 59_000] },
  { timeout: 70_000, answers: [69_000] },
  { timeout: 1000, answers: [999, 1999, 2500, 3400] },
  { timeout: 0, answers: [] },
].map((scenario) => {
  let now = 0;
  const pending: { at: number; run: () => void }[] = [];
  const events: unknown[] = [];
  Object.defineProperty(globalThis.performance, "now", { value: () => now, configurable: true });
  const fakeSetTimeout = (run: () => void, delay: number) => {
    pending.push({ at: now + delay, run });
    events.push({ timer: delay });
    return pending.length;
  };
  Object.defineProperty(globalThis, "setTimeout", { value: fakeSetTimeout, configurable: true, writable: true });
  let lastAnswer = 0;
  startRemoteRequestDeadline(
    scenario.timeout,
    () => lastAnswer,
    () => events.push({ expire: now }),
    () => undefined,
  );
  for (let guard = 0; pending.length > 0 && guard < 100; guard += 1) {
    const timer = pending.shift();
    if (!timer) break;
    now = timer.at;
    lastAnswer = Math.max(0, ...scenario.answers.filter((at) => at <= now));
    events.push({ fire: now, lastAnswer });
    timer.run();
  }
  return { ...scenario, events };
});
Object.defineProperty(globalThis, "setTimeout", { value: realSetTimeout, configurable: true, writable: true });

// --- host-key-handover: test keys made here ---
function keyPair() {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  return { pem: publicKey.export({ type: "spki", format: "pem" }).toString(), privateKey };
}
const keys = [keyPair(), keyPair(), keyPair(), keyPair()];
const rsa = generateKeyPairSync("rsa", { modulusLength: 2048 })
  .publicKey.export({ type: "spki", format: "pem" })
  .toString();
function handover(hostId: string, issuedAt: number, from: number, to: number): HostKeyHandover {
  const previous = keys[from];
  const next = keys[to];
  if (!previous || !next) throw new Error("no key");
  const body = { hostId, issuedAt, previousPublicKey: previous.pem, publicKey: next.pem };
  const statement = Buffer.from(hostKeyHandoverStatement(body));
  return {
    ...body,
    previousSignature: sign(null, statement, previous.privateKey).toString("base64url"),
    signature: sign(null, statement, next.privateKey).toString("base64url"),
  };
}
const h01 = handover("host-1", 100, 0, 1);
const h12 = handover("host-1", 200, 1, 2);
const h23 = handover("host-1", 300, 2, 3);
const other = handover("host-2", 150, 1, 2);
const flipped = {
  ...h12,
  signature: `${h12.signature.slice(0, 40)}${h12.signature[40] === "A" ? "B" : "A"}${h12.signature.slice(41)}`,
};
const badPrevious = { ...h12, previousSignature: h01.previousSignature };
const trailing = (() => {
  const last = h12.signature.slice(-1);
  const index = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_".indexOf(last);
  const sibling = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"[index ^ 1];
  return { ...h12, signature: `${h12.signature.slice(0, 85)}${sibling}` };
})();
const unicodeHost = handover('hôst- "q"', 400, 0, 1);
const pem = (index: number) => keys[index]?.pem ?? "";
const fingerprintOf = (index: number) => remoteHostFingerprint(pem(index));
const followCases = [
  { hostId: "host-1", trusted: 0, advertised: 1, handovers: [h01] },
  { hostId: "host-1", trusted: 0, advertised: 3, handovers: [h01, h12, h23] },
  { hostId: "host-1", trusted: 0, advertised: 3, handovers: [h23, h01, h12] },
  { hostId: "host-1", trusted: 0, advertised: 2, handovers: [h01, h12, h23] },
  { hostId: "host-1", trusted: 1, advertised: 1, handovers: [h01] },
  { hostId: "host-1", trusted: 0, advertised: 2, handovers: [h01, flipped] },
  { hostId: "host-1", trusted: 0, advertised: 2, handovers: [h01, badPrevious] },
  { hostId: "host-1", trusted: 0, advertised: 2, handovers: [h01, trailing] },
  { hostId: "host-1", trusted: 0, advertised: 2, handovers: [h01, other] },
  { hostId: "host-2", trusted: 1, advertised: 2, handovers: [other] },
  { hostId: "host-1", trusted: 0, advertised: 1, handovers: [] },
  { hostId: 'hôst- "q"', trusted: 0, advertised: 1, handovers: [unicodeHost] },
  { hostId: "host-1", trusted: 2, advertised: 0, handovers: [h01, h12] },
];
const follow = await Promise.all(
  followCases.map(async (entry) => ({
    hostId: entry.hostId,
    trustedFingerprint: fingerprintOf(entry.trusted),
    advertisedPublicKey: pem(entry.advertised),
    handovers: entry.handovers,
    followed: await Effect.runPromise(
      followHostKeyHandovers({
        hostId: entry.hostId,
        trustedFingerprint: fingerprintOf(entry.trusted),
        advertisedPublicKey: pem(entry.advertised),
        handovers: entry.handovers,
        verify: verifyHostKeySignature,
      }),
    ),
  })),
);
const changedCases = [
  { hostId: "host-1", key: 1, handovers: [h01] },
  { hostId: "host-1", key: 2, handovers: [h01, h12, h23] },
  { hostId: "host-1", key: 1, handovers: [h01, h12, { ...h01, issuedAt: 999 }] },
  { hostId: "host-1", key: 1, handovers: [h01, { ...h01, signature: h12.signature }] },
  { hostId: "host-1", key: 2, handovers: [flipped] },
  { hostId: "host-1", key: 2, handovers: [trailing] },
  { hostId: "host-2", key: 2, handovers: [h12] },
  { hostId: "host-1", key: 0, handovers: [h01] },
  { hostId: "host-1", key: 1, handovers: [] },
];
const changed = await Promise.all(
  changedCases.map(async (entry) => ({
    hostId: entry.hostId,
    publicKey: pem(entry.key),
    handovers: entry.handovers,
    changedAt: await Effect.runPromise(
      hostKeyChangedAt({
        hostId: entry.hostId,
        publicKey: pem(entry.key),
        handovers: entry.handovers,
        verify: verifyHostKeySignature,
      }),
    ),
  })),
);
const statement = Buffer.from(hostKeyHandoverStatement(h01));
const verifyCases = [
  { signature: h01.signature, message: hostKeyHandoverStatement(h01), key: pem(1) },
  { signature: h01.signature, message: hostKeyHandoverStatement(h01), key: pem(0) },
  { signature: h01.signature, message: `${hostKeyHandoverStatement(h01)} `, key: pem(1) },
  { signature: h01.signature, message: hostKeyHandoverStatement(h01), key: rsa },
  { signature: h01.signature, message: hostKeyHandoverStatement(h01), key: "not a key" },
  { signature: "", message: hostKeyHandoverStatement(h01), key: pem(1) },
  { signature: `${h01.signature}==`, message: hostKeyHandoverStatement(h01), key: pem(1) },
  {
    signature: h01.signature.replaceAll("-", "+").replaceAll("_", "/"),
    message: hostKeyHandoverStatement(h01),
    key: pem(1),
  },
  { signature: h01.signature, message: hostKeyHandoverStatement(h01), key: pem(1).replaceAll("\n", "\r\n") },
];
const verify = await Promise.all(
  verifyCases.map(async (entry) => ({
    ...entry,
    valid: await Effect.runPromise(verifyHostKeySignature(entry.signature, Buffer.from(entry.message), entry.key)),
  })),
);
const statements = [h01, unicodeHost, { ...h01, issuedAt: 1.5e21 }, { ...h01, issuedAt: 0 }].map((entry) => ({
  handover: entry,
  statement: hostKeyHandoverStatement(entry),
}));
void statement;

// --- instance transfer (team-api-requests) ---
const sha = (digit: string) => digit.repeat(64);
const goodExport = {
  exportId: "e1",
  size: 250,
  sha256: sha("a"),
  chunkBytes: 100,
  chunks: [sha("b"), sha("c"), sha("d")],
  warnings: ["w"],
};
const exportStates: unknown[] = [
  goodExport,
  { ...goodExport, extra: 1 },
  { ...goodExport, size: 300 },
  { ...goodExport, size: 301 },
  { ...goodExport, size: 0 },
  { ...goodExport, size: 2 * 1024 ** 3, chunkBytes: 100 * 1024 * 1024, chunks: Array(21).fill(sha("e")) },
  { ...goodExport, size: 2 * 1024 ** 3 - 1, chunkBytes: 100 * 1024 * 1024, chunks: Array(21).fill(sha("e")) },
  { ...goodExport, chunkBytes: 100 * 1024 * 1024 + 1, chunks: [sha("b")] },
  { ...goodExport, chunkBytes: 250.5, chunks: [sha("b")] },
  { ...goodExport, size: 250.0 },
  { ...goodExport, sha256: sha("A") },
  { ...goodExport, sha256: `${sha("a")}\n` },
  { ...goodExport, chunks: [sha("b"), sha("c"), 5] },
  { ...goodExport, warnings: [1] },
  { ...goodExport, warnings: [] },
  { ...goodExport, exportId: 1 },
  { ...goodExport, exportId: "" },
  { ...goodExport, warnings: undefined },
  null,
  [],
  "x",
];
const exportDecodes = exportStates.map((value) => {
  try {
    return { value: value ?? null, ok: decodeInstanceTransferExportState(value) };
  } catch (error) {
    return { value: value ?? null, error: error instanceof Error ? error.message : String(error) };
  }
});
// Some inputs break the type on purpose (`"yes"`, `null`); JSON.parse gives them the input type without a cast.
const exportInputs: ExportInstanceInput[] = JSON.parse(
  JSON.stringify([
    { agentIds: ["a"], includeFiles: true, includeSettings: false },
    { agentIds: [], includeFiles: false, includeSettings: true, includeHistory: true },
    {
      agentIds: ["a", "b"],
      includeFiles: true,
      includeSettings: true,
      includeHistory: true,
      includeChannelMessages: false,
    },
    { agentIds: ["a"], includeFiles: true, includeSettings: true, includeHistory: false, includeChannelMessages: true },
    {
      agentIds: ["a"],
      includeFiles: true,
      includeSettings: true,
      includeChannelMessages: null,
      includeServerPreferences: true,
    },
    { agentIds: ["a"], includeFiles: true, includeSettings: true, includeHistory: "yes", includeServerPreferences: 1 },
  ]),
);
const exportBodies = exportInputs.map((input) => ({
  input,
  body: JSON.parse(JSON.stringify(fullCopyExportBody(input))),
}));

const fixture = {
  retry: retryScenarios,
  ice,
  routes,
  knownRoutes,
  templates,
  profile,
  safe,
  readTimeouts,
  deadlines: deadlineScenarios,
  exportDecodes,
  exportBodies,
  handover: {
    fingerprints: keys.map((key) => ({ pem: key.pem, fingerprint: remoteHostFingerprint(key.pem) })),
    follow,
    changed,
    verify,
    statements,
  },
};
await Bun.write(join(import.meta.dir, "../fixtures/client.json"), `${JSON.stringify(fixture, null, 1)}\n`);
await Bun.write(join(import.meta.dir, "../../data/client-texts.json"), `${JSON.stringify(texts, null, 2)}\n`);
console.log(
  "client fixture:",
  Object.entries(fixture)
    .map(([name, value]) => `${name} ${Array.isArray(value) ? value.length : "*"}`)
    .join(", "),
);
