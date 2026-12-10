// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the fake bridge returns canned JSON for typed calls, and the fakes of the store and credentials have only what WhatsAppConnect reads.
// biome-ignore-all lint/plugin: the fake bridge takes and gives generic JSON, like RustBridgeClient.request.
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import type { MessagingHistoryStore } from "../../backend/messaging/messaging-history-store";
import type { MessagingCredentials } from "../../backend/messaging/messaging-service";
import type { MessagingStore } from "../../backend/messaging/messaging-store";
import {
  type ConnectionIdentity,
  type MessageTarget,
  MessagingAdapterError,
  type TransportSink,
  WhatsAppAnswerPartlySent,
  WhatsAppRefusedError,
} from "../../backend/messaging/messaging-types";
import { WhatsAppConnect } from "../../backend/messaging/whatsapp/whatsapp-connect";
import { WhatsAppRuntime } from "../../backend/messaging/whatsapp/whatsapp-runtime";
import { type RustBridgeClient, RustBridgeRpcError, type RustBridgeStatus } from "./client";
import { ADAPTER_FAILED, type DirectBridge, UNKNOWN_HANDLE } from "./messaging-direct";
import {
  RustWhatsAppConnections,
  rustWhatsAppDriver,
  rustWhatsAppForApp,
  WHATSAPP_CONN_EVENT,
} from "./whatsapp-driver";
import { RustWhatsAppRuntime, WHATSAPP_FAILED, WHATSAPP_HOST_EVENT } from "./whatsapp-runtime";

type Handler = (params: Record<string, unknown>) => unknown;

function fakeBridge(handlers: Record<string, Handler>) {
  const events = new Set<(name: string, payload: unknown) => void>();
  const statuses = new Set<(status: RustBridgeStatus) => void>();
  const calls: Array<[string, Record<string, unknown>]> = [];
  // As `lazyBridge`: a call waits while the core is not ready, and the status listeners hear `ready` first.
  let current: RustBridgeStatus = "ready";
  const waiting: Array<() => void> = [];
  const bridge: DirectBridge = {
    request: (async (method: string, params?: unknown) => {
      while (current !== "ready") await new Promise<void>((resolve) => waiting.push(resolve));
      const input = (params ?? {}) as Record<string, unknown>;
      calls.push([method, input]);
      const handler = handlers[method];
      if (!handler) throw new Error(`unexpected ${method}`);
      return handler(input);
    }) as DirectBridge["request"],
    onEvent: (listener) => {
      events.add(listener);
      return () => events.delete(listener);
    },
    onStatus: (listener) => {
      statuses.add(listener);
      return () => statuses.delete(listener);
    },
  };
  return {
    bridge,
    calls,
    methods: () => calls.map(([method]) => method),
    host: (payload: unknown) => {
      for (const listener of [...events]) listener(WHATSAPP_HOST_EVENT, payload);
    },
    conn: (payload: unknown) => {
      for (const listener of [...events]) listener(WHATSAPP_CONN_EVENT, payload);
    },
    status: (status: RustBridgeStatus) => {
      current = status;
      for (const listener of [...statuses]) listener(status);
      if (status === "ready") for (const resume of waiting.splice(0)) resume();
    },
  };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

async function until(check: () => boolean): Promise<void> {
  for (let tries = 0; tries < 50 && !check(); tries++) await settle();
  expect(check()).toBe(true);
}

const NUMBER = "15551234567";

interface Fixture {
  senders?: Array<{ id: string; kind: "contact" | "group"; name: string; readOnly: boolean }>;
  values?: Record<string, string> | null;
}

function connectWith(runtime: WhatsAppRuntime, fixture: Fixture = {}) {
  const record = {
    connectionId: "C1",
    platform: "whatsapp",
    workspaceId: NUMBER,
    workspaceName: "Ann",
    enabled: true,
  };
  const store = {
    connectionForWorkspace: (_platform: string, workspaceId: string) => (workspaceId === NUMBER ? record : null),
    connection: (connectionId: string) => (connectionId === "C1" ? record : null),
    connections: () => [record],
    allowedSenders: () => fixture.senders ?? [],
  } as unknown as MessagingStore;
  const credentials = {
    get: () => fixture.values ?? null,
    status: () => (fixture.values ? "saved" : "missing"),
    set: () => Effect.void,
  } as unknown as MessagingCredentials;
  const prepare = vi.fn((_workspaceId: string, _workspaceName: string) => Effect.succeed("C1"));
  const finish = vi.fn((_connectionId: string, _values: Record<string, string>) => Effect.void);
  const connect = new WhatsAppConnect({
    runtime,
    store,
    history: {} as MessagingHistoryStore,
    credentials,
    hooks: {
      prepare,
      finish,
      dispatch: (operation) => {
        void Effect.runPromise(operation).catch(() => undefined);
      },
    },
  });
  return { connect, prepare, finish };
}

function linkBridge(extra: Record<string, Handler> = {}) {
  return fakeBridge({
    "whatsapp:init": () => null,
    "whatsapp:store.open": () => ({ state: "stopped", linked: false, me: null }),
    "whatsapp:session.start": () => null,
    "whatsapp:session.stop": () => null,
    "whatsapp:store.promote": () => null,
    "whatsapp:store.delete": () => null,
    "whatsapp:session.send": () => "WELCOME1",
    "whatsapp:reply": () => true,
    ...extra,
  });
}

describe("rustWhatsAppForApp", () => {
  const getBridge = () => undefined as RustBridgeClient | undefined;

  it("keeps the TypeScript connector unless both switches are on", () => {
    expect(rustWhatsAppForApp(getBridge, "/tmp/wa", {})).toBeNull();
    expect(rustWhatsAppForApp(getBridge, "/tmp/wa", { CODEBOT_RUST_WHATSAPP: "1" })).toBeNull();
    expect(rustWhatsAppForApp(getBridge, "/tmp/wa", { CODEBOT_RUST_CORE: "1" })).toBeNull();
  });

  it("gives the Rust runtime and driver when on", () => {
    const rust = rustWhatsAppForApp(getBridge, "/tmp/wa", { CODEBOT_RUST_WHATSAPP: "1", CODEBOT_RUST_CORE: "1" });
    expect(rust?.runtime).toBeInstanceOf(RustWhatsAppRuntime);
    expect(rust?.runtime).toBeInstanceOf(WhatsAppRuntime);
    expect(rust?.driver.platform).toBe("whatsapp");
    expect(rust?.driver.requiredCredential).toBe("whatsappStoreKey");
    rust?.dispose();
  });
});

describe("linking a number with the Rust runtime", () => {
  it("shows the QR code, then saves the linked number and sends the welcome", async () => {
    const fake = linkBridge();
    const runtime = new RustWhatsAppRuntime({ root: "/data/whatsapp", bridge: fake.bridge });
    const { connect, prepare, finish } = connectWith(runtime);
    const started = await Effect.runPromise(connect.startLink({ method: "qr", phoneNumber: null, ownNumber: true }));
    expect(started.status).toBe("waiting");
    await until(() => fake.methods().includes("whatsapp:session.start"));
    const [init, open, start] = fake.calls;
    expect(init).toEqual(["whatsapp:init", { root: "/data/whatsapp" }]);
    expect(open?.[0]).toBe("whatsapp:store.open");
    const storeId = open?.[1].storeId as string;
    expect(storeId).toMatch(/^link-[0-9a-f-]{36}$/u);
    expect(Buffer.from(open?.[1].key as string, "base64")).toHaveLength(32);
    expect(open?.[1].pairing).toBe(true);
    expect(start).toEqual(["whatsapp:session.start", { storeId, codeLink: false }]);

    fake.host({ type: "opened", storeId, state: "stopped", linked: false, me: null });
    fake.host({ type: "session", storeId, state: "connecting", linked: false, me: null });
    fake.host({ type: "session", storeId, qr: "2@QR", linked: false, me: null });
    expect(connect.linkState()).toMatchObject({ status: "waiting", qr: "2@QR" });

    fake.host({
      type: "session",
      storeId,
      state: "open",
      linked: true,
      me: { id: `${NUMBER}:4@s.whatsapp.net`, name: "Ann" },
    });
    await until(() => connect.linkState().status === "linked");
    expect(connect.linkState()).toMatchObject({ status: "linked", workspaceId: NUMBER, error: null });
    expect(prepare).toHaveBeenCalledWith(NUMBER, "Ann (+•••••••4567)");
    const values = finish.mock.calls[0]?.[1];
    expect(values).toMatchObject({ storeId, ownNumber: "1", whatsappStoreKey: open?.[1].key });
    expect(fake.calls).toContainEqual(["whatsapp:store.promote", { storeId }]);
    await until(() => fake.methods().includes("whatsapp:session.send"));
    expect(fake.calls).toContainEqual([
      "whatsapp:session.send",
      { storeId, jid: `${NUMBER}@s.whatsapp.net`, text: sourceText("status.messaging.whatsappWelcomeOwn") },
    ]);
    expect(runtime.get(storeId)?.session.socket()).toBeTruthy();
  });

  it("asks for a phone code once and shows it cleaned", async () => {
    const pairingCode = vi.fn(() => "abcd-efgh");
    const fake = linkBridge({ "whatsapp:session.pairingCode": pairingCode });
    const runtime = new RustWhatsAppRuntime({ root: "/data/whatsapp", bridge: fake.bridge });
    const { connect } = connectWith(runtime);
    await Effect.runPromise(connect.startLink({ method: "code", phoneNumber: NUMBER, ownNumber: false }));
    await until(() => fake.methods().includes("whatsapp:session.start"));
    const storeId = fake.calls[1]?.[1].storeId as string;
    expect(fake.calls[2]).toEqual(["whatsapp:session.start", { storeId, codeLink: true }]);
    fake.host({ type: "session", storeId, state: "connecting", linked: false, me: null });
    fake.host({ type: "session", storeId, qr: "2@QR1", linked: false, me: null });
    fake.host({ type: "session", storeId, qr: "2@QR2", linked: false, me: null });
    await until(() => connect.linkState().code !== null);
    expect(connect.linkState()).toMatchObject({ status: "waiting", code: "ABCDEFGH", qr: null });
    expect(pairingCode).toHaveBeenCalledTimes(1);
    expect(fake.calls).toContainEqual(["whatsapp:session.pairingCode", { storeId, phoneNumber: NUMBER }]);
  });

  it("fails as unavailable when the store does not open, and deletes it", async () => {
    const fake = linkBridge({
      "whatsapp:store.open": () => {
        throw new RustBridgeRpcError(WHATSAPP_FAILED, "locked", { code: "locked" });
      },
    });
    const runtime = new RustWhatsAppRuntime({ root: "/data/whatsapp", bridge: fake.bridge });
    const { connect } = connectWith(runtime);
    await Effect.runPromise(connect.startLink({ method: "qr", phoneNumber: null, ownNumber: true }));
    await until(() => connect.linkState().status === "failed");
    expect(connect.linkState()).toMatchObject({ status: "failed", error: "unavailable" });
    await until(() => fake.methods().includes("whatsapp:store.delete"));
    // The session start waited for the open, which failed: it never went out.
    expect(fake.methods()).not.toContain("whatsapp:session.start");
  });

  it("fails as refused when the phone logs the link out", async () => {
    const fake = linkBridge();
    const runtime = new RustWhatsAppRuntime({ root: "/data/whatsapp", bridge: fake.bridge });
    const { connect } = connectWith(runtime);
    await Effect.runPromise(connect.startLink({ method: "qr", phoneNumber: null, ownNumber: true }));
    await until(() => fake.methods().includes("whatsapp:session.start"));
    const storeId = fake.calls[1]?.[1].storeId as string;
    fake.host({ type: "session", storeId, state: "logged_out", linked: false, me: null });
    await until(() => connect.linkState().status === "failed");
    expect(connect.linkState().error).toBe("refused");
  });
});

describe("the Rust asks", () => {
  it("answers the sender rules and pairing requests with WhatsAppConnect's policy", async () => {
    const fake = linkBridge();
    const runtime = new RustWhatsAppRuntime({ root: "/data/whatsapp", bridge: fake.bridge });
    connectWith(runtime, {
      values: { storeId: "S1", whatsappStoreKey: "a2V5", ownNumber: "0" },
      senders: [
        { id: "4915112345678", kind: "contact", name: "Bob", readOnly: false },
        { id: "120363@g.us", kind: "group", name: "Team", readOnly: true },
        { id: "4915199999999", kind: "contact", name: "4915199999999", readOnly: false },
      ],
    });
    fake.host({ type: "ask", askId: 7, question: "rules", workspaceId: NUMBER });
    await until(() => fake.methods().includes("whatsapp:reply"));
    expect(fake.calls.at(-1)).toEqual([
      "whatsapp:reply",
      {
        askId: 7,
        value: {
          ownNumber: false,
          contacts: [
            ["4915112345678", "Bob"],
            ["4915199999999", ""],
          ],
          groups: ["120363@g.us"],
          readOnly: ["120363@g.us"],
        },
      },
    ]);
    fake.host({
      type: "ask",
      askId: 8,
      question: "pairing",
      workspaceId: NUMBER,
      senderId: "4917000000000",
      name: "Eve",
    });
    await until(() => fake.calls.filter(([method]) => method === "whatsapp:reply").length === 2);
    const pairing = fake.calls.at(-1)?.[1];
    expect(pairing?.askId).toBe(8);
    expect(pairing?.value).toMatchObject({ created: true, code: expect.stringMatching(/^[A-Z2-9]{6}$/u) });
    fake.host({ type: "ask", askId: 9, question: "rules", workspaceId: "other" });
    await until(() => fake.calls.filter(([method]) => method === "whatsapp:reply").length === 3);
    expect(fake.calls.at(-1)?.[1]).toEqual({
      askId: 9,
      value: { ownNumber: true, contacts: [], groups: [], readOnly: [] },
    });
  });
});

const target: MessageTarget = {
  platformChannelId: "4915112345678@s.whatsapp.net",
  replyThreadId: null,
  quoteMessageId: null,
} as unknown as MessageTarget;

const identity: ConnectionIdentity = {
  workspaceId: NUMBER,
  workspaceName: "Ann (+•••••••4567)",
  botUserId: NUMBER,
  appId: "whatsapp",
  missingScopes: [],
};

const CREDENTIALS = { storeId: "S1", whatsappStoreKey: "a2V5", ownNumber: "0" };

function driverBridge(extra: Record<string, Handler> = {}) {
  let next = 0;
  return fakeBridge({
    "whatsapp:init": () => null,
    "whatsapp:conn.open": () => ({ handle: ++next }),
    "whatsapp:conn.identify": () => identity,
    "whatsapp:conn.start": () => null,
    "whatsapp:conn.close": () => null,
    "whatsapp:conn.reconnect": () => null,
    "whatsapp:reply": () => true,
    ...extra,
  });
}

function recordingSink() {
  const seen: unknown[] = [];
  const sink: TransportSink = {
    state: (state, detail) => seen.push(["state", state, detail]),
    message: (message) => seen.push(["message", message]),
    action: (action) => seen.push(["action", action]),
  };
  return { sink, seen };
}

function driverWith(fake: ReturnType<typeof fakeBridge>, fixture: Fixture = {}) {
  const runtime = new RustWhatsAppRuntime({ root: "/data/whatsapp", bridge: fake.bridge });
  connectWith(runtime, { values: CREDENTIALS, ...fixture });
  const connections = new RustWhatsAppConnections(runtime);
  return { runtime, connections, driver: rustWhatsAppDriver(connections) };
}

describe("the Rust WhatsApp driver", () => {
  it("fails a first call with not_connected when the service no longer runs the connection", async () => {
    const fake = driverBridge();
    const { driver } = driverWith(fake);
    const adapter = driver.createAdapter(CREDENTIALS, {
      connectionId: "C1",
      isCurrent: () => false,
      rateLimited: () => undefined,
    });
    const failure = await Effect.runPromise(Effect.flip(adapter.post(target, { text: "hi" })));
    expect(failure.cause).toEqual(new Error("not_connected"));
    expect(fake.calls).toEqual([]);
  });

  it("opens the connection on first use and sends the adapter calls", async () => {
    const fake = driverBridge({ "whatsapp:conn.call": ({ op }) => (op === "post" ? "M1" : null) });
    const { driver } = driverWith(fake);
    const adapter = driver.createAdapter(CREDENTIALS, { connectionId: "C1", rateLimited: () => undefined });
    expect(await Effect.runPromise(adapter.identify())).toEqual(identity);
    expect(await Effect.runPromise(adapter.post(target, { text: "hi @4915112345678" }))).toBe("M1");
    expect(fake.calls).toEqual([
      ["whatsapp:init", { root: "/data/whatsapp" }],
      ["whatsapp:conn.open", { connectionId: "C1", credentials: CREDENTIALS }],
      ["whatsapp:conn.identify", { handle: 1 }],
      ["whatsapp:conn.call", { handle: 1, op: "post", args: { target, body: { text: "hi @4915112345678" } } }],
    ]);
    expect(adapter.mention(NUMBER)).toBe(`@${NUMBER}`);
    expect(adapter.directChat?.(target)).toEqual({ userId: "4915112345678", threadKey: "dm" });
    adapter.rememberPost?.(target, "M1", "hi");
    await until(() => fake.calls.length === 5);
    expect(fake.calls[4]).toEqual([
      "whatsapp:conn.call",
      { handle: 1, op: "rememberPost", args: { target, postId: "M1", text: "hi" } },
    ]);
  });

  it("turns the Rust errors back into the WhatsApp error classes", async () => {
    const fake = driverBridge({
      "whatsapp:conn.call": ({ op }) => {
        const data =
          op === "post"
            ? { kind: "whatsappRefused", code: "463" }
            : op === "postAnswer"
              ? { kind: "whatsappPartlySent", cause: { kind: "other", message: "not_confirmed" } }
              : { kind: "other", message: "place_not_allowed" };
        throw new RustBridgeRpcError(ADAPTER_FAILED, "failed", data);
      },
    });
    const { driver } = driverWith(fake);
    const adapter = driver.createAdapter(CREDENTIALS, { connectionId: "C1", rateLimited: () => undefined });
    const refused = await Effect.runPromise(Effect.flip(adapter.post(target, { text: "hi" })));
    expect(refused).toBeInstanceOf(MessagingAdapterError);
    expect(refused.cause).toBeInstanceOf(WhatsAppRefusedError);
    expect((refused.cause as WhatsAppRefusedError).code).toBe("whatsapp_463");
    const partly = await Effect.runPromise(Effect.flip(adapter.postAnswer(target, "a", "M0")));
    expect(partly.cause).toBeInstanceOf(WhatsAppAnswerPartlySent);
    expect((partly.cause as WhatsAppAnswerPartlySent).cause).toEqual(new Error("not_confirmed"));
    const local = await Effect.runPromise(Effect.flip(adapter.places()));
    expect(local.cause).toEqual(new Error("place_not_allowed"));
  });

  it("opens again when the core forgot the handle", async () => {
    let first = true;
    const fake = driverBridge({
      "whatsapp:conn.call": ({ handle }) => {
        if (first) {
          first = false;
          throw new RustBridgeRpcError(UNKNOWN_HANDLE, "closed");
        }
        return `name-${String(handle)}`;
      },
    });
    const { driver } = driverWith(fake);
    const adapter = driver.createAdapter(CREDENTIALS, { connectionId: "C1", rateLimited: () => undefined });
    expect(await Effect.runPromise(adapter.authorName("4915112345678"))).toBe("name-2");
    expect(fake.methods().filter((method) => method === "whatsapp:conn.open")).toHaveLength(2);
  });

  it("starts the transport with the history connection and feeds its events to the sink", async () => {
    const fake = driverBridge();
    const { driver } = driverWith(fake);
    const adapter = driver.createAdapter(CREDENTIALS, { connectionId: "C1", rateLimited: () => undefined });
    await Effect.runPromise(adapter.identify());
    const transport = driver.createTransport(CREDENTIALS, identity);
    const { sink, seen } = recordingSink();
    transport.start(sink);
    await until(() => fake.methods().includes("whatsapp:conn.start"));
    expect(fake.calls.at(-1)).toEqual(["whatsapp:conn.start", { handle: 1, identity, historyConnectionId: "C1" }]);
    fake.conn({ handle: 1, connectionId: "C1", type: "state", state: "connected" });
    fake.conn({ handle: 1, connectionId: "C1", type: "message", message: { messageId: "W1" } });
    fake.conn({ handle: 2, connectionId: "C1", type: "message", message: { messageId: "other" } });
    expect(seen).toEqual([
      ["state", "connected", undefined],
      ["message", { messageId: "W1" }],
    ]);
    transport.reconnect();
    await until(() => fake.methods().includes("whatsapp:conn.reconnect"));
    await Effect.runPromise(transport.stop());
    expect(fake.calls.at(-1)).toEqual(["whatsapp:conn.close", { handle: 1 }]);
    fake.conn({ handle: 1, connectionId: "C1", type: "state", state: "error" });
    expect(seen).toHaveLength(2);
  });

  it("reports a transport that could not start as reconnecting", async () => {
    const fake = driverBridge({
      "whatsapp:conn.start": () => {
        throw new Error("core gone");
      },
    });
    const { driver } = driverWith(fake);
    driver.createAdapter(CREDENTIALS, { connectionId: "C1", rateLimited: () => undefined });
    const { sink, seen } = recordingSink();
    driver.createTransport(CREDENTIALS, identity).start(sink);
    await until(() => seen.length === 1);
    expect(seen).toEqual([["state", "reconnecting", undefined]]);
  });

  it("needs the adapter before the transport", () => {
    const { driver } = driverWith(driverBridge());
    expect(() => driver.createTransport({ storeId: "S9", whatsappStoreKey: "a2V5" }, identity)).toThrow();
  });

  it("maps a contact's number to its chat once the adapter is in use", async () => {
    const fake = driverBridge();
    const { driver } = driverWith(fake, {
      senders: [{ id: "4915112345678", kind: "contact", name: "Bob", readOnly: false }],
    });
    const adapter = driver.createAdapter(CREDENTIALS, { connectionId: "C1", rateLimited: () => undefined });
    expect(adapter.placeId?.("+49 151 12345678")).toBe("+49 151 12345678");
    await Effect.runPromise(adapter.identify());
    fake.host({ type: "opened", storeId: "S1", state: "open", linked: true, me: { id: `${NUMBER}:4@s.whatsapp.net` } });
    expect(adapter.placeId?.("+49 151 12345678")).toBe("4915112345678@s.whatsapp.net");
    expect(adapter.placeId?.(NUMBER)).toBe(`${NUMBER}@s.whatsapp.net`);
    expect(adapter.placeId?.("4917000000000")).toBe("4917000000000");
    expect(adapter.placeId?.("120363@g.us")).toBe("120363@g.us");
  });
});

describe("a restart of the Rust core", () => {
  it("leaves a store that opens while the core starts the first time alone", async () => {
    const fake = linkBridge();
    const runtime = new RustWhatsAppRuntime({ root: "/data/whatsapp", bridge: fake.bridge });
    const { connect } = connectWith(runtime);
    fake.status("starting");
    await Effect.runPromise(connect.startLink({ method: "qr", phoneNumber: null, ownNumber: true }));
    fake.status("ready");
    await until(() => fake.methods().includes("whatsapp:session.start"));
    expect(connect.linkState().status).toBe("waiting");
  });

  it("fails a running link as unavailable and starts the store calls with whatsapp:init again", async () => {
    const fake = linkBridge();
    const runtime = new RustWhatsAppRuntime({ root: "/data/whatsapp", bridge: fake.bridge });
    const { connect } = connectWith(runtime);
    fake.status("ready");
    await Effect.runPromise(connect.startLink({ method: "qr", phoneNumber: null, ownNumber: true }));
    await until(() => fake.methods().includes("whatsapp:session.start"));
    const storeId = fake.calls[1]?.[1].storeId as string;
    fake.status("restarting");
    fake.status("ready");
    await until(() => connect.linkState().status === "failed");
    expect(connect.linkState().error).toBe("unavailable");
    expect(runtime.get(storeId)).toBeNull();
    // The failed link deletes its store in the new core, which gets its folder first.
    await until(() => fake.methods().filter((method) => method === "whatsapp:init").length === 2);
    await until(() => fake.methods().includes("whatsapp:store.delete"));
    expect(fake.calls.at(-1)).toEqual(["whatsapp:store.delete", { storeId }]);
  });

  it("reports the running connections as reconnecting and starts them again", async () => {
    const fake = driverBridge();
    const { driver } = driverWith(fake);
    fake.status("ready");
    const adapter = driver.createAdapter(CREDENTIALS, { connectionId: "C1", rateLimited: () => undefined });
    await Effect.runPromise(adapter.identify());
    const { sink, seen } = recordingSink();
    driver.createTransport(CREDENTIALS, identity).start(sink);
    await until(() => fake.methods().includes("whatsapp:conn.start"));
    fake.status("restarting");
    expect(seen).toEqual([["state", "reconnecting", undefined]]);
    fake.status("ready");
    await until(() => fake.methods().filter((method) => method === "whatsapp:conn.start").length === 2);
    expect(fake.calls.at(-1)).toEqual(["whatsapp:conn.start", { handle: 2, identity, historyConnectionId: "C1" }]);
    // Events of the old handle no longer reach the sink; the new handle's do.
    fake.conn({ handle: 1, connectionId: "C1", type: "state", state: "error" });
    fake.conn({ handle: 2, connectionId: "C1", type: "state", state: "connected" });
    expect(seen).toEqual([
      ["state", "reconnecting", undefined],
      ["state", "connected", undefined],
    ]);
  });

  it("starts a transport once when the core becomes ready while it opens", async () => {
    const fake = driverBridge();
    const { driver } = driverWith(fake);
    fake.status("starting");
    driver.createAdapter(CREDENTIALS, { connectionId: "C1", rateLimited: () => undefined });
    const { sink, seen } = recordingSink();
    driver.createTransport(CREDENTIALS, identity).start(sink);
    expect(fake.calls).toEqual([]);
    fake.status("ready");
    await until(() => fake.methods().includes("whatsapp:conn.start"));
    for (let tick = 0; tick < 5; tick++) await settle();
    expect(fake.methods()).toEqual(["whatsapp:init", "whatsapp:conn.open", "whatsapp:conn.start"]);
    expect(seen).toEqual([]);
  });

  it("gives a core that lost its folder the folder again, and calls once more", async () => {
    let lost = true;
    const fake = linkBridge({
      "whatsapp:store.promote": () => {
        if (!lost) return null;
        lost = false;
        throw new RustBridgeRpcError(WHATSAPP_FAILED, "no folder", { code: "not_ready" });
      },
    });
    const runtime = new RustWhatsAppRuntime({ root: "/data/whatsapp", bridge: fake.bridge });
    runtime.promote("S1");
    await until(() => fake.calls.length === 4);
    expect(fake.calls).toEqual([
      ["whatsapp:init", { root: "/data/whatsapp" }],
      ["whatsapp:store.promote", { storeId: "S1" }],
      ["whatsapp:init", { root: "/data/whatsapp" }],
      ["whatsapp:store.promote", { storeId: "S1" }],
    ]);
  });
});
