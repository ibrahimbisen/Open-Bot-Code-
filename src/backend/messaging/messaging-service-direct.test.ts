// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the fakes implement only what the direct-mode paths of the service use.
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import {
  type MessagingCredentials,
  MessagingDirectPlaceRequired,
  type MessagingDirectPort,
  MessagingDirectUnavailable,
  MessagingService,
} from "./messaging-service";
import type { MessagingConnectionRecord } from "./messaging-store";
import type { MessagingThreads } from "./messaging-threads";
import type {
  ConnectionIdentity,
  MessagingAdapter,
  MessagingDriver,
  MessagingIngress,
  TransportSink,
} from "./messaging-types";

function fakeStore() {
  const records = new Map<string, MessagingConnectionRecord>();
  let next = 0;
  return {
    connections: () => [...records.values()],
    connection: (id: string) => records.get(id) ?? null,
    connectionForWorkspace: (platform: string, workspaceId: string) =>
      [...records.values()].find((r) => r.platform === platform && r.workspaceId === workspaceId) ?? null,
    ensureConnection: (platform: MessagingConnectionRecord["platform"], workspaceId: string, workspaceName: string) => {
      const found = [...records.values()].find((r) => r.platform === platform && r.workspaceId === workspaceId);
      if (found) return found;
      const record: MessagingConnectionRecord = {
        connectionId: `conn-${++next}`,
        platform,
        workspaceId,
        workspaceName,
        enabled: false,
        botUserId: null,
        appId: null,
        orchestratorAgentId: null,
        lastErrorCode: null,
      };
      records.set(record.connectionId, record);
      return record;
    },
    updateConnection: (id: string, patch: Partial<MessagingConnectionRecord>) => {
      const record = records.get(id);
      if (record) records.set(id, { ...record, ...patch });
    },
    allowedRoles: () => [],
  };
}

function fakeCredentials() {
  const values = new Map<string, Record<string, string>>();
  const credentials: MessagingCredentials = {
    keys: () => [...values.keys()],
    status: (id) => (values.has(id) ? "saved" : "missing"),
    get: (id) => values.get(id) ?? null,
    set: (id, value) => Effect.sync(() => void values.set(id, value)),
    clear: (id) => Effect.sync(() => void values.delete(id)),
    retain: () => Effect.void,
  };
  return { credentials, values };
}

const identity: ConnectionIdentity = {
  workspaceId: "1",
  workspaceName: "Home",
  botUserId: "77",
  appId: "77",
  missingScopes: [],
};

function fakeDriver() {
  const sinks: TransportSink[] = [];
  const created: Array<Record<string, string>> = [];
  const driver: MessagingDriver = {
    platform: "discord",
    requiredCredential: "guildId",
    createAdapter: (credentials) => {
      created.push(credentials);
      return { platform: "discord", identify: () => Effect.succeed(identity) } as unknown as MessagingAdapter;
    },
    createTransport: () => ({
      start: (sink) => void sinks.push(sink),
      reconnect: () => undefined,
      stop: () => Effect.void,
    }),
  };
  return { driver, sinks, created };
}

function setup(withDirect = true) {
  const store = fakeStore();
  const { credentials, values } = fakeCredentials();
  const { driver, sinks, created } = fakeDriver();
  const threads = {
    store,
    history: { forget: vi.fn(), prune: () => [] },
    onActivity: () => () => undefined,
    setContextSource: () => undefined,
    setOwnerPostSource: () => undefined,
    setHistorySource: () => undefined,
    setOutbound: () => undefined,
  } as unknown as MessagingThreads;
  const port: MessagingDirectPort = {
    probe: vi.fn(async (_platform, _tokens, place?: string) => ({
      botUserId: "77",
      botName: "my-bot",
      appId: "77",
      places: [{ id: "1", name: "Home", kind: "server" }],
      ...(place ? { place: { id: place, name: "Home", kind: "server" } } : {}),
      missingScopes: [],
    })),
    save: vi.fn(async () => undefined),
    forget: vi.fn(async () => true),
  };
  const ingress = {
    handle: () => undefined,
    onState: () => () => undefined,
    reconnect: vi.fn(),
    acquire: () => () => undefined,
    state: () => "online",
  } as unknown as MessagingIngress;
  const discordApp = {
    authorize: vi.fn(() => Effect.succeed("https://relay.example/authorize")),
    unlink: vi.fn(() => Effect.void),
    openExternal: vi.fn(async () => undefined),
  };
  const service = new MessagingService({
    threads,
    agents: {
      listAgents: () => [],
      onEvent: () => () => undefined,
    } as never,
    credentials,
    drivers: [driver],
    downloadsRoot: "/nonexistent",
    ingress,
    discordApp,
    ...(withDirect ? { direct: port } : {}),
  });
  return { service, store, values, port, sinks, created, discordApp, ingress };
}

describe("MessagingService direct mode", () => {
  it("connects the user's own bot without any relay call and keeps no token in the token file", async () => {
    const t = setup();
    await Effect.runPromise(t.service.start());
    const tokens = { botToken: "secret-token" };
    const connected = await Effect.runPromise(t.service.connectDirect("discord", tokens, "1"));
    expect(connected).toEqual({ workspaceId: "1", workspaceName: "Home", missingScopes: [] });
    expect(t.port.probe).toHaveBeenCalledWith("discord", tokens, "1");
    const record = t.store.connectionForWorkspace("discord", "1");
    expect(record).toMatchObject({
      enabled: true,
      workspaceName: "Home",
      botUserId: "77",
      appId: "77",
      lastErrorCode: null,
    });
    const connectionId = record?.connectionId ?? "";
    expect(t.port.save).toHaveBeenCalledWith(connectionId, "discord", tokens);
    const saved = t.values.get(connectionId);
    expect(saved).toEqual({
      mode: "direct",
      connectionId,
      appId: "77",
      botUserId: "77",
      guildId: "1",
      guildName: "Home",
    });
    expect(JSON.stringify([...t.values.values()])).not.toContain("secret-token");
    expect(t.created).toEqual([saved]);
    expect(t.sinks).toHaveLength(1);
    t.sinks[0]?.state("connected");
    expect(t.service.discordOverview().connections[0]).toMatchObject({
      state: "connected",
      workspaceId: "1",
      mode: "direct",
    });

    // a refused token is shown, but never sent to the relay
    t.sinks[0]?.state("invalid_token");
    await vi.waitFor(() => expect(t.store.connection(connectionId)?.lastErrorCode).toBe("invalid_token"));
    expect(t.discordApp.unlink).not.toHaveBeenCalled();
    expect(t.service.discordOverview().connections[0]?.state).toBe("invalid_token");

    // reconnect restarts the bot instead of opening the relay's sign-in page
    expect(await Effect.runPromise(t.service.reconnect("discord", "1", true))).toBeNull();
    expect(t.discordApp.authorize).not.toHaveBeenCalled();
    expect(t.created).toHaveLength(2);
    expect(t.store.connection(connectionId)?.lastErrorCode).toBeNull();

    // disconnect forgets the tokens in the secret store, not at the relay
    await Effect.runPromise(t.service.disconnectDiscordGuild("1"));
    expect(t.port.forget).toHaveBeenCalledWith(connectionId);
    expect(t.discordApp.unlink).not.toHaveBeenCalled();
    expect(t.values.has(connectionId)).toBe(false);
    expect(t.store.connection(connectionId)?.enabled).toBe(false);
    expect(t.service.discordOverview().connections).toEqual([]);
    await Effect.runPromise(t.service.stop());
  });

  it("needs the place of the bot, and the Rust core", async () => {
    const t = setup();
    await Effect.runPromise(t.service.start());
    expect(t.service.directModeAvailable()).toBe(true);
    const noPlace = await Effect.runPromise(Effect.flip(t.service.connectDirect("discord", { botToken: "x" })));
    expect(noPlace.cause).toBeInstanceOf(MessagingDirectPlaceRequired);
    expect(t.port.save).not.toHaveBeenCalled();
    expect(t.store.connections()).toEqual([]);
    await Effect.runPromise(t.service.stop());

    const off = setup(false);
    expect(off.service.directModeAvailable()).toBe(false);
    const failure = await Effect.runPromise(Effect.flip(off.service.probeDirect("discord", { botToken: "x" })));
    expect(failure.cause).toBeInstanceOf(MessagingDirectUnavailable);
    expect(String(failure.cause)).toContain("CODEBOT_RUST_MESSAGING");
  });

  it("leaves relay connections on the relay paths", async () => {
    const t = setup();
    await Effect.runPromise(t.service.start());
    const record = t.store.ensureConnection("discord", "2", "Relay");
    t.values.set(record.connectionId, { guildId: "2", guildName: "Relay", appId: "9" });
    t.store.updateConnection(record.connectionId, { enabled: true, lastErrorCode: "invalid_token" });
    expect(t.service.discordOverview().connections[0]?.mode).toBeUndefined();
    await Effect.runPromise(t.service.reconnect("discord", "2", false));
    expect(t.discordApp.authorize).toHaveBeenCalled();
    await Effect.runPromise(t.service.disconnectDiscordGuild("2"));
    expect(t.discordApp.unlink).toHaveBeenCalledWith("2");
    expect(t.port.forget).not.toHaveBeenCalled();
    await Effect.runPromise(t.service.stop());
  });
});
