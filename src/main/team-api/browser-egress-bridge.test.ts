// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the WebRTC bridge double stands in for the app's TeamWebRtcBridge.
// The team side of the Rust browser host's computer proxy: `egress.open` events become streams on the real egress mux
// (BrowserEgressHost over a back-to-back pair of BrowserEgressMux, as over the WebRTC channel), piped to a loopback
// bridge that speaks the `BridgeLink` handshake of crates/browser `computer.rs`.
import { EventEmitter } from "node:events";
import { connect, createServer, type Server, type Socket } from "node:net";
import { Effect } from "effect";
import { afterEach, describe, expect, it } from "vitest";
import { BrowserEgressHost } from "../browser-egress-host";
import { type BrowserEgressFrame, BrowserEgressMux } from "../browser-egress-mux";
import type { BrowserEgressRefusal, BrowserHostEvent } from "../rust-bridge/browser";
import type { TeamWebRtcBridge } from "../team-webrtc-bridge";
import {
  attachBrowserEgressBridge,
  BrowserEgressBridge,
  type BrowserEgressOpen,
  bridgePort,
  egressRefusalOf,
} from "./browser-egress-bridge";

const cleanups: Array<() => void | Promise<void>> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

function listen(server: Server): Promise<number> {
  return new Promise((resolve) => {
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      resolve(typeof address === "object" && address ? address.port : 0);
    });
    cleanups.push(() => new Promise<void>((done) => server.close(() => done())));
  });
}

/** A site on this computer that sends back what it gets. */
async function echoSite(): Promise<number> {
  const sockets = new Set<Socket>();
  const server = createServer((socket) => {
    sockets.add(socket);
    socket.on("error", () => socket.destroy());
    socket.pipe(socket);
  });
  cleanups.push(() => {
    for (const socket of sockets) socket.destroy();
  });
  return listen(server);
}

/** The loopback bridge of `BridgeLink`: reads `<token> <requestId>\n`, then hands over the rest as the stream. */
async function hostBridge(token: string) {
  const accepted = new Map<string, (socket: Socket) => void>();
  const early = new Map<string, Socket>();
  const sockets = new Set<Socket>();
  const server = createServer((socket) => {
    sockets.add(socket);
    socket.on("error", () => socket.destroy());
    let line = Buffer.alloc(0);
    const onData = (chunk: Buffer) => {
      line = Buffer.concat([line, chunk]);
      const end = line.indexOf(10);
      if (end < 0) return;
      socket.off("data", onData);
      socket.pause();
      const [given, requestId, extra] = line.subarray(0, end).toString().split(" ");
      const rest = line.subarray(end + 1);
      if (rest.length > 0) socket.unshift(rest);
      if (given !== token || !requestId || extra !== undefined) return socket.destroy();
      const waiter = accepted.get(requestId);
      if (waiter) waiter(socket);
      else early.set(requestId, socket);
    };
    socket.on("data", onData);
  });
  cleanups.push(() => {
    for (const socket of sockets) socket.destroy();
  });
  const port = await listen(server);
  return {
    address: `127.0.0.1:${port}`,
    stream: (requestId: string) =>
      new Promise<Socket>((resolve) => {
        const ready = early.get(requestId);
        if (ready) resolve(ready);
        else accepted.set(requestId, resolve);
      }),
  };
}

/** The member's computer: a host-side mux that opens 127.0.0.1 ports, wired back to back with BrowserEgressHost. */
function memberChannel(options: { refuseHosts?: Record<string, Exclude<BrowserEgressRefusal, "closed">> } = {}) {
  const rtc = new EventEmitter();
  const opened: string[] = [];
  const member: BrowserEgressMux = new BrowserEgressMux({
    send: async (frame) => {
      await Promise.resolve();
      rtc.emit("egressData", "peer-1", frame);
    },
    onRequest: ({ stream, host, port }) => {
      const refusal = options.refuseHosts?.[host];
      if (refusal) return stream.refuse(refusal);
      opened.push(`${host}:${port}`);
      const site = connect({ host: "127.0.0.1", port });
      site.once("connect", () => {
        site.once("close", () => stream.destroy());
        stream.once("close", () => site.destroy());
        void stream.opened().then(() => {
          site.pipe(stream);
          stream.pipe(site);
        });
      });
      site.once("error", () => stream.refuse("connect"));
    },
    onFailure: () => {},
  });
  const bridge = Object.assign(rtc, {
    sendEgress: (_peerId: string, frame: BrowserEgressFrame) =>
      Effect.promise(async () => {
        await Promise.resolve();
        member.receive(frame);
      }),
    closeEgress: () => Effect.void,
  }) as unknown as TeamWebRtcBridge;
  const host = new BrowserEgressHost(bridge);
  cleanups.push(() => {
    host.dispose();
    member.close();
  });
  return {
    host,
    opened,
    connect: () => {
      host.peerMemberChanged("peer-1", "member-1");
      rtc.emit("egressOpen", "peer-1");
    },
  };
}

function refusals() {
  const list: Array<[string, BrowserEgressRefusal]> = [];
  return {
    list,
    refuse: (requestId: string, reason: BrowserEgressRefusal) => {
      list.push([requestId, reason]);
      return Promise.resolve({ refused: true });
    },
  };
}

function openEvent(overrides: Partial<BrowserEgressOpen>): BrowserEgressOpen {
  return {
    kind: "egress.open",
    requestId: "e1",
    memberId: "member-1",
    host: "127.0.0.1",
    port: 1,
    bridge: "127.0.0.1:1",
    token: "token-1",
    ...overrides,
  };
}

function read(socket: Socket, bytes: number): Promise<Buffer> {
  return new Promise((resolve, reject) => {
    const parts: Buffer[] = [];
    let size = 0;
    const onData = (chunk: Buffer) => {
      parts.push(chunk);
      size += chunk.length;
      if (size < bytes) return;
      socket.off("data", onData);
      resolve(Buffer.concat(parts));
    };
    socket.on("data", onData);
    socket.once("error", reject);
    socket.resume();
  });
}

describe("bridgePort and egressRefusalOf", () => {
  it("take only a loopback bridge and map the open errors", async () => {
    expect(bridgePort("127.0.0.1:4100")).toBe(4100);
    for (const bad of ["10.0.0.1:4100", "localhost:4100", "127.0.0.1:0", "127.0.0.1:70000", "127.0.0.1", "[::1]:80"])
      expect(bridgePort(bad)).toBeNull();
    const { BrowserEgressRefusedError } = await import("../browser-egress-mux");
    const { RelayAddressRefused } = await import("../../backend/browser-profiles/browser-proxy-relay");
    expect(egressRefusalOf(new BrowserEgressRefusedError("lookup"))).toBe("lookup");
    expect(egressRefusalOf(new BrowserEgressRefusedError("closed"))).toBe("closed");
    expect(egressRefusalOf(new RelayAddressRefused())).toBe("address");
    expect(egressRefusalOf(new Error("x"))).toBe("connect");
  });
});

describe("BrowserEgressBridge over the egress mux", () => {
  it("pipes the browser's bytes to the site on the member's computer and back, through the credit windows", async () => {
    const site = await echoSite();
    const channel = memberChannel();
    channel.connect();
    const host = await hostBridge("token-1");
    const { list, refuse } = refusals();
    const bridge = new BrowserEgressBridge({ exit: (memberId) => channel.host.exit(memberId), refuse });
    cleanups.push(() => bridge.close());
    await bridge.handle(openEvent({ requestId: "e1", port: site, bridge: host.address }));
    const stream = await host.stream("e1");
    expect(list).toEqual([]);
    expect(channel.opened).toEqual([`127.0.0.1:${site}`]);
    expect(bridge.links).toBe(1);
    stream.write("hello");
    expect((await read(stream, 5)).toString()).toBe("hello");
    // Four times the 256 KiB window: the mux must wait for credit both ways.
    const big = Buffer.alloc(1024 * 1024 + 7);
    for (let index = 0; index < big.length; index += 1) big[index] = (index * 31) % 251;
    const echoed = read(stream, big.length);
    stream.write(big);
    expect((await echoed).equals(big)).toBe(true);
    stream.destroy();
    await expect.poll(() => bridge.links).toBe(0);
  });

  it("refuses with the reason when the stream does not open", async () => {
    const site = await echoSite();
    const channel = memberChannel({ refuseHosts: { "nowhere.test": "lookup" } });
    const host = await hostBridge("token-1");
    const { list, refuse } = refusals();
    const bridge = new BrowserEgressBridge({ exit: (memberId) => channel.host.exit(memberId), refuse });
    cleanups.push(() => bridge.close());
    await bridge.handle(openEvent({ requestId: "offline", port: site, bridge: host.address }));
    channel.connect();
    await bridge.handle(openEvent({ requestId: "bad-host", host: "bad host", port: site, bridge: host.address }));
    await bridge.handle(openEvent({ requestId: "lookup", host: "nowhere.test", port: site, bridge: host.address }));
    await bridge.handle(openEvent({ requestId: "not-loopback", port: site, bridge: `10.0.0.1:${site}` }));
    expect(list).toEqual([
      ["offline", "closed"],
      ["bad-host", "address"],
      ["lookup", "lookup"],
      ["not-loopback", "connect"],
    ]);
    expect(bridge.links).toBe(0);
  });

  it("refuses and ends the member stream when the bridge does not take the connection", async () => {
    const site = await echoSite();
    const channel = memberChannel();
    channel.connect();
    const closedBridge = createServer();
    const port = await listen(closedBridge);
    await new Promise<void>((done) => closedBridge.close(() => done()));
    const { list, refuse } = refusals();
    const bridge = new BrowserEgressBridge({ exit: (memberId) => channel.host.exit(memberId), refuse });
    cleanups.push(() => bridge.close());
    await bridge.handle(openEvent({ requestId: "e9", port: site, bridge: `127.0.0.1:${port}` }));
    expect(list).toEqual([["e9", "connect"]]);
    expect(channel.opened).toEqual([`127.0.0.1:${site}`]);
    expect(bridge.links).toBe(0);
  });

  it("refuses an open that takes too long, and every open after close", async () => {
    const { list, refuse } = refusals();
    const never = () => (_target: unknown, signal: AbortSignal) =>
      new Promise<never>((_resolve, reject) => signal.addEventListener("abort", () => reject(new Error("aborted"))));
    const slow = new BrowserEgressBridge({ exit: never, refuse, openTimeoutMs: 20 });
    await slow.handle(openEvent({ requestId: "slow" }));
    const closing = new BrowserEgressBridge({
      exit: () => (_target, signal) =>
        new Promise((_resolve, reject) =>
          signal.addEventListener("abort", async () => {
            const { BrowserEgressRefusedError } = await import("../browser-egress-mux");
            reject(new BrowserEgressRefusedError("closed"));
          }),
        ),
      refuse,
    });
    const pending = closing.handle(openEvent({ requestId: "pending" }));
    closing.close();
    await pending;
    await closing.handle(openEvent({ requestId: "after" }));
    expect(list).toEqual([
      ["slow", "connect"],
      ["pending", "closed"],
      ["after", "closed"],
    ]);
  });

  it("serves the egress.open events of a browser host", async () => {
    const site = await echoSite();
    const channel = memberChannel();
    channel.connect();
    const bridgeHost = await hostBridge("token-2");
    const listeners: Array<(event: BrowserHostEvent) => void> = [];
    const { list, refuse } = refusals();
    const bridge = attachBrowserEgressBridge(
      { onEvent: (listener) => listeners.push(listener), egressRefuse: refuse },
      (memberId) => channel.host.exit(memberId),
    );
    cleanups.push(() => bridge.close());
    for (const listener of listeners) {
      listener({ kind: "exited" });
      listener(openEvent({ requestId: "e5", token: "token-2", port: site, bridge: bridgeHost.address }));
      listener(openEvent({ requestId: "e6", token: "token-2", memberId: "member-2", bridge: bridgeHost.address }));
    }
    const stream = await bridgeHost.stream("e5");
    stream.write("ping");
    expect((await read(stream, 4)).toString()).toBe("ping");
    await expect.poll(() => list).toEqual([["e6", "closed"]]);
  });
});
