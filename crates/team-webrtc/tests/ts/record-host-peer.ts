// Records `TeamWebRtcHostPeer` (src/main/team-webrtc-host-peer.ts) for `tests/host_peer_replay.rs`. The real TS peer
// runs with a fake bridge, a real `TeamStore` in a test folder and a fake local Team API on 127.0.0.1 (HTTP routes and
// the `/v1/events` socket from the fixture). Each step gives the peer one input; the recording keeps what the peer did
// in that step: the frames it sent, the peers it disconnected, the HTTP requests and event scopes the Team API saw, and
// the callbacks it made. Values that change from run to run are placeholders (`<hostId>`, `<owner>`, `<hostNonce>`,
// `<hostSignature>`, `<token>`, `<port>`). Run with Node (the Electron main process fetch is Node's):
//   $OBC/tools/heavy.sh node node_modules/tsx/dist/cli.mjs crates/team-webrtc/tests/ts/record-host-peer.ts

import { generateKeyPairSync, sign, verify } from "node:crypto";
import { EventEmitter } from "node:events";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type IncomingMessage } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import { Effect } from "effect";
import { WebSocketServer } from "ws";
import {
  decodeTeamProtocolV2AuthFrame,
  encodeTeamProtocolV2Frame,
  teamProtocolV2AuthenticationTranscript,
} from "../../../../packages/contracts/src/team-protocol/webrtc-framing";
import { runCauseEffect } from "../../../../src/backend/effect-boundary";
import { RemoteWorkflowError } from "../../../../src/main/remote-service-effects";
import { TeamStore } from "../../../../src/main/team-store";
import { TeamWebRtcHostPeer } from "../../../../src/main/team-webrtc-host-peer";

const OBC = process.env.OBC;
if (!OBC) throw new Error("Source tools/env.sh first (OBC).");
const DATA = join(OBC, "data/team-rtc/record-host-peer");
const FIXTURE = join(import.meta.dirname, "../fixtures/host-peer.json");
const REPO = join(import.meta.dirname, "../../../..");
const PEER = "peer-1";
const TICKET = "ticket-1";
const SESSION = "session-1";
const CLIENT_NONCE = "client-nonce-0000000001";
const FINGERPRINTS = { localFingerprint: "host-fp", remoteFingerprint: "client-fp" };
// 2100-01-01: the session does not end during the recording.
const EXPIRES = 4_102_444_800;
const APP_VERSION = "9.9.9";

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
interface Route {
  method: string;
  path: string;
  status: number;
  contentType: string;
  body: Json;
}

const compatibility = JSON.parse(
  readFileSync(join(REPO, "packages/contracts/src/team-protocol/fixtures/v9/host-compatibility.json"), "utf8"),
);
const routes: Route[] = [
  { method: "GET", path: "/v1/compatibility", status: 200, contentType: "application/json", body: compatibility },
  { method: "GET", path: "/v1/empty", status: 204, contentType: "", body: null },
  { method: "GET", path: "/v1/broken", status: 500, contentType: "text/plain", body: "boom" },
  {
    method: "POST",
    path: "/v1/created",
    status: 409,
    contentType: "application/json",
    body: { error: "Taken.", code: "conflict" },
  },
  {
    method: "POST",
    path: "/v1/remote-screen/sessions/s-1/authorize",
    status: 200,
    contentType: "application/json; charset=utf-8",
    body: { authorized: true, viewerUrl: "http://127.0.0.1:1/viewer", note: "ünï ☃" },
  },
  {
    method: "GET",
    path: "/v1/remote-screen/sessions/s-1/viewer-state",
    status: 200,
    contentType: "application/json",
    body: { state: "open", count: 2 },
  },
];
const fallback: Route = {
  method: "*",
  path: "*",
  status: 404,
  contentType: "application/json",
  body: { error: "Nope", code: "not_found" },
};
const events: Json[] = [{ type: "vault-changed" }, { type: "vault-changed" }];

const request = (requestId: string, payload: Json, operation = "http.request") =>
  ({
    kind: "data",
    channel: "rpc",
    data: encodeTeamProtocolV2Frame({ version: 2, type: "request", requestId, operation, payload }),
  }) as const;
type Input =
  | { kind: "incoming" }
  | { kind: "connected" }
  | { kind: "auth-init"; signature: "valid" | "bad" }
  | { kind: "auth-complete" }
  | { kind: "data"; channel: string; data: string }
  | { kind: "disconnected" };
const scenarios: { name: string; inputs: Input[] }[] = [
  {
    name: "signs in, forwards requests and streams events",
    inputs: [
      { kind: "incoming" },
      { kind: "connected" },
      { kind: "auth-init", signature: "valid" },
      { kind: "auth-complete" },
      request("r1", { method: "GET", path: "/v1/compatibility", body: null, capabilities: ["opencode"] }),
      request("r2", { method: "GET", path: "/v1/missing?x=1", body: null, capabilities: ["opencode"] }),
      request("r3", { method: "POST", path: "/v1/created", body: { a: 1 }, capabilities: ["opencode"] }),
      request("r3", { method: "POST", path: "/v1/created", body: { a: 1 }, capabilities: ["opencode"] }),
      request("r4", { method: "GET", path: "/v1/compatibility", body: null }, "other.operation"),
      request("r5", { method: "GET", path: "/v2/compatibility", body: null, capabilities: ["opencode"] }),
      request("r6", { method: "GET", path: "/v1/empty", body: null, capabilities: ["opencode"] }),
      request("r7", { method: "GET", path: "/v1/broken", body: null, capabilities: ["opencode"] }),
      request("r8", { method: "GET", path: "/v1/compatibility", body: null, capabilities: [] }),
      request("r9", {
        method: "GET",
        path: "/v1/compatibility",
        body: null,
        capabilities: ["opencode", "local-providers-v3"],
      }),
      request("r10", {
        method: "POST",
        path: "/v1/remote-screen/sessions/s-1/authorize",
        body: { code: "123" },
        capabilities: ["opencode"],
      }),
      request("r10", {
        method: "POST",
        path: "/v1/remote-screen/sessions/s-1/authorize",
        body: { code: "123" },
        capabilities: ["opencode"],
      }),
      request("r11", {
        method: "GET",
        path: "/v1/remote-screen/sessions/s-1/viewer-state",
        body: null,
        capabilities: ["opencode"],
      }),
      request("r11", {
        method: "GET",
        path: "/v1/remote-screen/sessions/s-1/viewer-state",
        body: null,
        capabilities: ["opencode"],
      }),
      {
        kind: "data",
        channel: "events",
        data: encodeTeamProtocolV2Frame({ version: 2, type: "event-ack", throughSequence: 0 }),
      },
      { kind: "data", channel: "rpc", data: "not json" },
      { kind: "disconnected" },
    ],
  },
  {
    name: "a bad signature is refused",
    inputs: [{ kind: "incoming" }, { kind: "connected" }, { kind: "auth-init", signature: "bad" }],
  },
  {
    name: "a request before the sign-in ends the connection",
    inputs: [
      { kind: "incoming" },
      { kind: "connected" },
      request("r1", { method: "GET", path: "/v1/compatibility", body: null, capabilities: ["opencode"] }),
    ],
  },
];

interface Seen {
  sends: Json[];
  disconnects: string[];
  http: Json[];
  scopes: Json[];
  hooks: Json[];
}
const fresh = (): Seen => ({ sends: [], disconnects: [], http: [], scopes: [], hooks: [] });
let seen = fresh();
let changedAt = Date.now();
const note = <K extends keyof Seen>(kind: K, value: Seen[K][number]) => {
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: recorder script, the shape is the one this script wrote
  (seen[kind] as Seen[K][number][]).push(value);
  changedAt = Date.now();
};

/** The fake local Team API. */
function startTeamApi(): Promise<number> {
  const sockets = new WebSocketServer({ noServer: true, handleProtocols: () => "codebot-team-v1" });
  const server = createServer((incoming: IncomingMessage, response) => {
    const chunks: Buffer[] = [];
    incoming.on("data", (chunk: Buffer) => chunks.push(chunk));
    incoming.on("end", () => {
      const body = Buffer.concat(chunks);
      note("http", {
        method: incoming.method ?? "",
        path: incoming.url ?? "",
        headers: Object.fromEntries(Object.entries(incoming.headers).map(([key, value]) => [key, String(value)])),
        body: body.length ? body.toString("utf8") : null,
      });
      const route =
        routes.find((candidate) => candidate.method === incoming.method && candidate.path === incoming.url) ?? fallback;
      if (route.contentType) response.setHeader("Content-Type", route.contentType);
      response.writeHead(route.status);
      response.end(
        route.status === 204 ? undefined : typeof route.body === "string" ? route.body : JSON.stringify(route.body),
      );
    });
  });
  server.on("upgrade", (incoming, socket, head) => {
    if (incoming.url !== "/v1/events") return socket.destroy();
    sockets.handleUpgrade(incoming, socket, head, (ws) => {
      note("http", {
        method: "WS",
        path: incoming.url ?? "",
        headers: { "sec-websocket-protocol": String(incoming.headers["sec-websocket-protocol"]) },
        body: null,
      });
      ws.on("message", (data) => {
        note("scopes", JSON.parse(String(data)));
        for (const event of events) ws.send(JSON.stringify(event));
      });
    });
  });
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: recorder script, the shape is the one this script wrote
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve((server.address() as AddressInfo).port)));
}

/** The bridge as the host peer and its file transfer use it. */
class FakeBridge extends EventEmitter {
  readonly send = (peerId: string, channel: string, data: string | ArrayBuffer) =>
    Effect.sync(() => {
      note("sends", {
        peerId,
        channel,
        data: typeof data === "string" ? data : { base64: Buffer.from(data).toString("base64") },
      });
    });
  readonly disconnectPeer = (peerId: string) => Effect.sync(() => note("disconnects", peerId));
}

/** Waits until nothing new happened for 300 ms (at most 10 s). */
async function settle(): Promise<void> {
  const started = Date.now();
  changedAt = Date.now();
  while (Date.now() - changedAt < 300 && Date.now() - started < 10_000) await new Promise((r) => setTimeout(r, 25));
}

rmSync(DATA, { recursive: true, force: true });
mkdirSync(DATA, { recursive: true });
const port = await startTeamApi();
const client = generateKeyPairSync("ed25519", {
  publicKeyEncoding: { type: "spki", format: "pem" },
  privateKeyEncoding: { type: "pkcs8", format: "pem" },
});
const recorded = [];
for (const [index, scenario] of scenarios.entries()) {
  const store = new TeamStore(join(DATA, `team-${index}.json`));
  await runCauseEffect(store.initialize());
  const identity = await runCauseEffect(store.configure("Loopback Server", "Owner.One", "a long enough password"));
  const hostId = identity.serverId;
  const owner = store.getOwnerMemberId();
  if (!owner) throw new Error("No owner.");
  const hostPublicKey = identity.publicKey;
  const claims = {
    sessionId: SESSION,
    hostId,
    userId: "user-1",
    membershipId: owner,
    role: "owner" as const,
    authEpoch: 1,
    sessionExpiresAt: EXPIRES,
    clientPublicKey: client.publicKey,
  };
  const bridge = new FakeBridge();
  const peer = new TeamWebRtcHostPeer(
    {
      // biome-ignore lint/nursery/noUnsafeTypeAssertion: recorder script, the shape is the one this script wrote
      bridge: bridge as never,
      store,
      appVersion: APP_VERSION,
      transferDirectory: join(DATA, `transfers-${index}`),
      memberConnected: (membershipId, role) => note("hooks", ["memberConnected", membershipId, role]),
      peerMemberChanged: (peerId, membershipId) => note("hooks", ["peerMemberChanged", peerId, membershipId]),
      pathChanged: (sessionId, lost) => note("hooks", ["pathChanged", sessionId, lost]),
      verifyClientTicket: (ticket) =>
        ticket === TICKET
          ? Effect.succeed(claims)
          : Effect.fail(new RemoteWorkflowError({ cause: new Error("Unknown ticket.") })),
    },
    { peerId: PEER, hostId, localApiPort: port },
  );
  let hostNonce = "";
  let hostSignature = "";
  let token = "";
  const steps = [];
  for (const input of scenario.inputs) {
    seen = fresh();
    if (input.kind === "incoming") {
      await Effect.runPromise(
        peer.incoming({
          hostId,
          connectionId: "connection-1",
          sessionId: SESSION,
          userId: "user-1",
          membershipId: owner,
          role: "owner",
          sessionExpiresAt: EXPIRES,
        }),
      );
    } else if (input.kind === "connected") {
      bridge.emit("connected", PEER, FINGERPRINTS);
    } else if (input.kind === "auth-init") {
      const transcript = teamProtocolV2AuthenticationTranscript({
        hostId,
        sessionId: SESSION,
        ticket: TICKET,
        clientPublicKey: client.publicKey,
        clientNonce: CLIENT_NONCE,
        clientFingerprint: FINGERPRINTS.remoteFingerprint,
        hostFingerprint: FINGERPRINTS.localFingerprint,
      });
      const signature =
        input.signature === "valid"
          ? sign(null, Buffer.from(transcript), client.privateKey).toString("base64url")
          : sign(null, Buffer.from(`${transcript}x`), client.privateKey).toString("base64url");
      bridge.emit(
        "data",
        PEER,
        "rpc",
        encodeTeamProtocolV2Frame({
          version: 2,
          type: "auth-init",
          ticket: TICKET,
          clientPublicKey: client.publicKey,
          clientNonce: CLIENT_NONCE,
          signature,
        }),
      );
    } else if (input.kind === "auth-complete") {
      bridge.emit(
        "data",
        PEER,
        "rpc",
        encodeTeamProtocolV2Frame({ version: 2, type: "auth-complete", clientNonce: CLIENT_NONCE, hostNonce }),
      );
    } else if (input.kind === "data") {
      bridge.emit("data", PEER, input.channel, input.data);
    } else {
      bridge.emit("disconnected", PEER);
    }
    await settle();
    for (const send of seen.sends) {
      // biome-ignore lint/nursery/noUnsafeTypeAssertion: recorder script, the shape is the one this script wrote
      const data = (send as { data: Json }).data;
      if (typeof data !== "string") continue;
      try {
        const frame = decodeTeamProtocolV2AuthFrame(data);
        if (frame.type === "auth-ready") {
          hostNonce = frame.hostNonce;
          hostSignature = frame.signature;
          const transcript = teamProtocolV2AuthenticationTranscript({
            hostId,
            sessionId: SESSION,
            ticket: TICKET,
            clientPublicKey: client.publicKey,
            clientNonce: CLIENT_NONCE,
            hostNonce,
            clientFingerprint: FINGERPRINTS.remoteFingerprint,
            hostFingerprint: FINGERPRINTS.localFingerprint,
          });
          if (!verify(null, Buffer.from(transcript), hostPublicKey, Buffer.from(hostSignature, "base64url")))
            throw new Error("The host signature does not verify.");
        }
      } catch (error) {
        if (error instanceof Error && error.message.includes("host signature")) throw error;
      }
    }
    for (const http of seen.http) {
      // biome-ignore lint/nursery/noUnsafeTypeAssertion: recorder script, the shape is the one this script wrote
      const authorization = (http as { headers: Record<string, string> }).headers.authorization;
      if (authorization?.startsWith("Bearer ")) token = authorization.slice("Bearer ".length);
    }
    const placeholders: [string, string][] = [
      [hostSignature, "<hostSignature>"],
      [hostNonce, "<hostNonce>"],
      [token, "<token>"],
      [hostId, "<hostId>"],
      [owner, "<owner>"],
      [`127.0.0.1:${port}`, "127.0.0.1:<port>"],
    ];
    let text = JSON.stringify(seen);
    for (const [value, placeholder] of placeholders) if (value) text = text.split(value).join(placeholder);
    steps.push({ input, ...JSON.parse(text) });
  }
  await Effect.runPromise(peer.dispose());
  recorded.push({ name: scenario.name, steps });
}
writeFileSync(
  FIXTURE,
  `${JSON.stringify(
    {
      appVersion: APP_VERSION,
      peerId: PEER,
      ticket: TICKET,
      sessionId: SESSION,
      clientNonce: CLIENT_NONCE,
      fingerprints: FINGERPRINTS,
      expires: EXPIRES,
      client: { publicKey: client.publicKey, privateKey: client.privateKey },
      routes,
      fallback,
      events,
      scenarios: recorded,
    },
    null,
    2,
  )}\n`,
);
console.log(`${recorded.length} scenarios -> ${FIXTURE}`);
process.exit(0);
