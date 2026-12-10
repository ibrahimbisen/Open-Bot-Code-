// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the fake core gives canned JSON, and the requests take partial values.
// biome-ignore-all lint/plugin: the fake core takes and gives generic JSON, like RustBridgeClient.request.
import type { DiscordApiRequest } from "@codebot/contracts/signal-protocol/discord-api";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import {
  DiscordApiError,
  type IngressDelivery,
  type IngressState,
  TelegramCallError,
} from "../../backend/messaging/messaging-types";
import { RustBridgeRpcError } from "./client";
import {
  answerFromCore,
  deliveryForCore,
  deliveryFromCore,
  githubFromCore,
  type RelayRequest,
  rustRelayIngress,
  webhookFromCore,
} from "./messaging-ingress";
import { ADAPTER_FAILED } from "./messaging-proxy";

type Handler = (params: Record<string, unknown>) => unknown;

function fakeCore(handlers: Record<string, Handler> = {}) {
  const calls: Array<[string, Record<string, unknown>]> = [];
  const pending: Array<() => void> = [];
  let holding = false;
  const request = (async (method: string, params?: Record<string, unknown>) => {
    const input = params ?? {};
    calls.push([method, input]);
    // While `holding`, answers wait for `answer()`.
    if (holding) await new Promise<void>((resolve) => pending.push(resolve));
    const handler = handlers[method];
    return handler ? handler(input) : null;
  }) as RelayRequest;
  return {
    request,
    calls,
    methods: () => calls.map(([method]) => method),
    hold: () => {
      holding = true;
    },
    answer: () => {
      holding = false;
      for (const resolve of pending.splice(0)) resolve();
    },
  };
}

const snapshot = (state: IngressState, extra: Record<string, unknown> = {}) => ({
  state,
  telegram: false,
  slackRoutes: null,
  telegramRoutes: null,
  discordRoutes: null,
  webhookReady: false,
  githubReady: false,
  ...extra,
});

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("rustRelayIngress", () => {
  it("tells its listeners what changed, in the TypeScript ingress's order", async () => {
    const core = fakeCore({ "messaging:service.ingress": () => ({ version: 0, snapshot: snapshot("connecting") }) });
    const ingress = rustRelayIngress(core.request);
    expect(ingress.state()).toBe("unavailable");
    const order: string[] = [];
    ingress.onState((state) => order.push(`state ${state}`));
    ingress.onLinkedRoutes("slack", (ids) => order.push(`slack ${[...(ids ?? [])].join(",") || "all"}`));
    ingress.onLinkedRoutes("telegram", (ids) => order.push(`telegram ${[...(ids ?? [])].join(",") || "all"}`));
    const stopGuilds = ingress.onDiscordRoutes((guilds) => order.push(`guilds ${[...guilds].join(",")}`));
    // Before the loop opens, events are not its own.
    ingress.apply({ type: "ingress", change: "state", version: 9, snapshot: snapshot("online") });
    expect(ingress.state()).toBe("unavailable");
    await ingress.opened();
    expect(order).toEqual(["state connecting"]);
    ingress.apply({
      type: "ingress",
      change: "ready",
      version: 1,
      snapshot: snapshot("online", { telegram: true, slackRoutes: ["T1"], telegramRoutes: null }),
    });
    expect(order.slice(1)).toEqual(["slack T1", "telegram all", "state online"]);
    expect(ingress.telegram.available()).toBe(true);
    ingress.apply({
      type: "ingress",
      change: "discordRoutes",
      version: 2,
      snapshot: snapshot("online", { discordRoutes: ["G1", "G2"] }),
    });
    expect(order.at(-1)).toBe("guilds G1,G2");
    // The same version again, or an older one, changes nothing.
    ingress.apply({ type: "ingress", change: "state", version: 2, snapshot: snapshot("unavailable") });
    ingress.apply({ type: "ingress", change: "state", version: 1, snapshot: snapshot("no_host") });
    expect(ingress.state()).toBe("online");
    stopGuilds();
    ingress.apply({
      type: "ingress",
      change: "discordRoutes",
      version: 3,
      snapshot: snapshot("online", { discordRoutes: ["G3"] }),
    });
    expect(order.filter((entry) => entry.startsWith("guilds"))).toEqual(["guilds G1,G2"]);
    // A listener that comes later hears the linked routes at once.
    const late = vi.fn();
    ingress.apply({
      type: "ingress",
      change: "ready",
      version: 4,
      snapshot: snapshot("online", { slackRoutes: ["T2"] }),
    });
    ingress.onLinkedRoutes("slack", late);
    expect(late).toHaveBeenCalledWith(new Set(["T2"]));
    ingress.closed();
    expect(ingress.state()).toBe("unavailable");
    expect(order.at(-1)).toBe("state unavailable");
    expect(ingress.telegram.available()).toBe(false);
  });

  it("drops a state it read that is older than the events that came meanwhile", async () => {
    const core = fakeCore({ "messaging:service.ingress": () => ({ version: 1, snapshot: snapshot("connecting") }) });
    const ingress = rustRelayIngress(core.request);
    core.hold();
    const opening = ingress.opened();
    await settle();
    ingress.apply({ type: "ingress", change: "state", version: 2, snapshot: snapshot("online") });
    core.answer();
    await opening;
    expect(ingress.state()).toBe("online");
  });

  it("holds the core's ingress for the app, also when a release comes before the hold", async () => {
    let next = 0;
    const core = fakeCore({ "messaging:service.ingressAcquire": () => ({ holdId: ++next }) });
    const ingress = rustRelayIngress(core.request);
    // Not open: the hold waits for the loop.
    const early = ingress.acquire("telegram");
    await settle();
    expect(core.methods()).toEqual([]);
    await ingress.opened();
    await vi.waitFor(() =>
      expect(core.calls).toContainEqual(["messaging:service.ingressAcquire", { platform: "telegram" }]),
    );
    core.hold();
    const quick = ingress.acquire("slack");
    quick();
    core.answer();
    await vi.waitFor(() => expect(core.calls).toContainEqual(["messaging:service.ingressRelease", { holdId: 2 }]));
    early();
    await vi.waitFor(() => expect(core.calls).toContainEqual(["messaging:service.ingressRelease", { holdId: 1 }]));
    expect(core.methods().filter((method) => method === "messaging:service.ingressRelease")).toHaveLength(2);
  });

  it("calls Telegram and Discord through the core while it is open", async () => {
    const core = fakeCore({
      "messaging:service.ingress": () => ({ version: 0, snapshot: snapshot("online", { telegram: true }) }),
      "messaging:service.ingressTelegram": (params) => {
        if (params.method === "getMe") return { botId: "12", username: "codebot_bot" };
        throw new RustBridgeRpcError(ADAPTER_FAILED, "Too Many Requests", {
          kind: "telegram",
          errorCode: 429,
          description: "Too Many Requests",
          retryAfter: 3,
        });
      },
      "messaging:service.ingressTelegramDownload": () => null,
      "messaging:service.ingressTelegramUpload": () => 77,
      "messaging:service.ingressDiscord": (params) => {
        if (params.file) return { messageId: "m9" };
        if ((params.request as DiscordApiRequest).op === "member")
          throw new RustBridgeRpcError(ADAPTER_FAILED, "Discord member failed: unknown_guild", {
            kind: "discord",
            op: "member",
            code: "unknown_guild",
            retryAfterMs: null,
          });
        return { roles: "not a list" };
      },
    });
    const ingress = rustRelayIngress(core.request);
    await ingress.opened();
    expect(await Effect.runPromise(ingress.telegram.call("12", "getMe", {}))).toEqual({
      botId: "12",
      username: "codebot_bot",
    });
    expect(core.calls.at(-1)).toEqual([
      "messaging:service.ingressTelegram",
      { botId: "12", method: "getMe", params: {} },
    ]);
    const refused = await Effect.runPromise(
      Effect.flip(ingress.telegram.call("12", "sendMessage", { chat_id: -100, text: "hi" } as never)),
    );
    expect(refused.cause).toBeInstanceOf(TelegramCallError);
    expect((refused.cause as TelegramCallError).errorCode).toBe(429);
    expect((refused.cause as TelegramCallError).retryAfter).toBe(3);
    await Effect.runPromise(ingress.telegram.download("tok", "/downloads/in.bin", 1024));
    expect(core.calls.at(-1)).toEqual([
      "messaging:service.ingressTelegramDownload",
      { fileToken: "tok", destination: "/downloads/in.bin", maxBytes: 1024 },
    ]);
    expect(await Effect.runPromise(ingress.telegram.upload("up", "/files/out.txt"))).toBe(77);
    const upload = {
      op: "upload",
      guildId: "G1",
      channelId: "C1",
      replyTo: null,
      filename: "notes.txt",
    } as unknown as DiscordApiRequest;
    const uploaded = await Effect.runPromise(
      ingress.discord(upload, (value) => value, { bytes: new Uint8Array([104, 105]), mimeType: "text/plain" }),
    );
    expect(uploaded).toEqual({ messageId: "m9" });
    expect(core.calls.at(-1)).toEqual([
      "messaging:service.ingressDiscord",
      { request: upload, file: { bytesBase64: "aGk=", mimeType: "text/plain" } },
    ]);
    const roles = { op: "listRoles", guildId: "G1" } as unknown as DiscordApiRequest;
    const invalid = await Effect.runPromise(
      Effect.flip(
        ingress.discord(roles, () => {
          throw new Error("not a list");
        }),
      ),
    );
    expect(invalid.cause).toBeInstanceOf(DiscordApiError);
    expect((invalid.cause as DiscordApiError).code).toBe("invalid_answer");
    const member = { op: "member", guildId: "G1", userId: "U1" } as unknown as DiscordApiRequest;
    const unknownGuild = await Effect.runPromise(Effect.flip(ingress.discord(member, (value) => value)));
    expect((unknownGuild.cause as DiscordApiError).code).toBe("unknown_guild");
    ingress.reconnect();
    await vi.waitFor(() => expect(core.methods().at(-1)).toBe("messaging:service.ingressReconnect"));
    // Closed: the calls fail as the relay's do, and the core is not asked.
    ingress.closed();
    const asked = core.calls.length;
    const closed = await Effect.runPromise(Effect.flip(ingress.telegram.call("12", "getMe", {})));
    expect((closed.cause as TelegramCallError).errorCode).toBe(503);
    expect((closed.cause as TelegramCallError).message).toBe("relay_unavailable");
    const discordClosed = await Effect.runPromise(Effect.flip(ingress.discord(roles, (value) => value)));
    expect((discordClosed.cause as DiscordApiError).code).toBe("unavailable");
    ingress.reconnect();
    await settle();
    expect(core.calls).toHaveLength(asked);
  });

  it("shows no stale online state while a hold is on its way, and sends later calls after it", async () => {
    const answers = [
      // A new platform: the core closed the socket to open it again with the new ticket.
      { holdId: 1, version: 4, snapshot: snapshot("unavailable") },
      // A platform the socket has: nothing changed.
      { holdId: 2, version: 5, snapshot: snapshot("online", { telegram: true }) },
    ];
    const core = fakeCore({
      "messaging:service.ingress": () => ({ version: 3, snapshot: snapshot("online", { telegram: true }) }),
      "messaging:service.ingressAcquire": () => {
        const answer = answers.shift();
        if (!answer) throw new Error("The relay ingress is not open.");
        return answer;
      },
      "messaging:service.ingressTelegram": () => ({ messageId: 9 }),
    });
    const ingress = rustRelayIngress(core.request);
    await ingress.opened();
    const states: IngressState[] = [];
    ingress.onState((state) => states.push(state));
    expect(ingress.state()).toBe("online");
    expect(ingress.telegram.available()).toBe(true);

    core.hold();
    const first = ingress.acquire("telegram");
    // As the TypeScript ingress after `acquire`: not online, and Telegram waits.
    expect(ingress.state()).toBe("connecting");
    expect(ingress.telegram.available()).toBe(false);
    const call = Effect.runPromise(ingress.telegram.call("12", "getMe", {}));
    ingress.reconnect();
    await settle();
    // The call and the reconnect wait for the hold's answer: they reach the socket it opens.
    expect(core.methods()).toEqual(["messaging:service.ingress", "messaging:service.ingressAcquire"]);
    core.answer();
    expect(await call).toEqual({ messageId: 9 });
    await vi.waitFor(() =>
      expect(core.methods().slice(2).sort()).toEqual([
        "messaging:service.ingressReconnect",
        "messaging:service.ingressTelegram",
      ]),
    );
    expect(ingress.state()).toBe("unavailable");
    ingress.apply({ type: "ingress", change: "state", version: 5, snapshot: snapshot("online", { telegram: true }) });
    expect(ingress.telegram.available()).toBe(true);

    // A hold the socket has already: online again once the core answered.
    core.hold();
    const second = ingress.acquire("telegram");
    expect(ingress.state()).toBe("connecting");
    core.answer();
    await vi.waitFor(() => expect(ingress.state()).toBe("online"));
    // A failed hold does not leave the state hidden.
    const third = ingress.acquire("slack");
    expect(ingress.state()).toBe("connecting");
    await vi.waitFor(() => expect(ingress.state()).toBe("online"));
    expect(states).toEqual(["connecting", "unavailable", "online", "connecting", "online", "connecting", "online"]);
    for (const release of [first, second, third]) release();
    await vi.waitFor(() =>
      expect(core.calls.filter(([method]) => method === "messaging:service.ingressRelease")).toEqual([
        ["messaging:service.ingressRelease", { holdId: 1 }],
        ["messaging:service.ingressRelease", { holdId: 2 }],
      ]),
    );
  });

  it("holds the webhook and GitHub routes of the app on the core's socket", async () => {
    let next = 0;
    const core = fakeCore({ "messaging:service.ingressAcquire": () => ({ holdId: ++next }) });
    const ingress = rustRelayIngress(core.request);
    const early = ingress.acquireWebhooks();
    await ingress.opened();
    const github = ingress.acquireGitHub();
    const slack = ingress.acquire("slack");
    await vi.waitFor(() =>
      expect(core.calls.filter(([method]) => method === "messaging:service.ingressAcquire")).toEqual([
        ["messaging:service.ingressAcquire", { route: "webhooks" }],
        ["messaging:service.ingressAcquire", { route: "github" }],
        ["messaging:service.ingressAcquire", { platform: "slack" }],
      ]),
    );
    await settle();
    for (const release of [github, early, slack]) release();
    early();
    await vi.waitFor(() =>
      expect(core.calls.filter(([method]) => method === "messaging:service.ingressRelease")).toEqual([
        ["messaging:service.ingressRelease", { holdId: 2 }],
        ["messaging:service.ingressRelease", { holdId: 1 }],
        ["messaging:service.ingressRelease", { holdId: 3 }],
      ]),
    );
  });

  it("shows the routes ready only on a socket that no hold or reconnect on its way closes", async () => {
    const ready = snapshot("online", { webhookReady: true, githubReady: true });
    const answers = [
      { holdId: 1, version: 3, snapshot: snapshot("connecting") },
      { holdId: 2, version: 6, snapshot: ready },
    ];
    const core = fakeCore({
      "messaging:service.ingress": () => ({ version: 1, snapshot: ready }),
      "messaging:service.ingressAcquire": () => answers.shift(),
      "messaging:service.ingressReconnect": () => ({ version: 8, snapshot: snapshot("connecting") }),
    });
    const ingress = rustRelayIngress(core.request);
    expect([ingress.webhookReady(), ingress.githubReady()]).toEqual([false, false]);
    await ingress.opened();
    expect([ingress.webhookReady(), ingress.githubReady()]).toEqual([true, true]);
    // A new route closes the socket: not ready from the hold on, also once the core answered.
    core.hold();
    const github = ingress.acquireGitHub();
    expect([ingress.webhookReady(), ingress.githubReady()]).toEqual([false, false]);
    // The state shows `connecting` while the hold waits as well, so wait for the answer itself (microtasks only).
    core.answer();
    await settle();
    expect(ingress.state()).toBe("connecting");
    expect([ingress.webhookReady(), ingress.githubReady()]).toEqual([false, false]);
    // The core's events bring the readiness back, route by route.
    ingress.apply({ type: "ingress", change: "state", version: 4, snapshot: snapshot("online") });
    ingress.apply({
      type: "ingress",
      change: "webhookReady",
      version: 5,
      snapshot: snapshot("online", { webhookReady: true }),
    });
    expect([ingress.webhookReady(), ingress.githubReady()]).toEqual([true, false]);
    // A hold of a route the socket has: hidden until the answer, then ready again.
    core.hold();
    const again = ingress.acquireGitHub();
    expect(ingress.webhookReady()).toBe(false);
    core.answer();
    await vi.waitFor(() => expect([ingress.webhookReady(), ingress.githubReady()]).toEqual([true, true]));
    // A reconnect closes the socket at once: not ready, then the state the core answered.
    core.hold();
    ingress.reconnect();
    expect([ingress.webhookReady(), ingress.githubReady()]).toEqual([false, false]);
    core.answer();
    await vi.waitFor(() => expect(ingress.state()).toBe("connecting"));
    expect([ingress.webhookReady(), ingress.githubReady()]).toEqual([false, false]);
    ingress.apply({ type: "ingress", change: "githubReady", version: 9, snapshot: ready });
    expect([ingress.webhookReady(), ingress.githubReady()]).toEqual([true, true]);
    // An answer older than the events that came meanwhile changes nothing.
    ingress.reconnect();
    ingress.apply({ type: "ingress", change: "state", version: 10, snapshot: ready });
    await vi.waitFor(() =>
      expect(core.methods().filter((m) => m === "messaging:service.ingressReconnect")).toHaveLength(2),
    );
    await settle();
    expect(ingress.state()).toBe("online");
    expect([ingress.webhookReady(), ingress.githubReady()]).toEqual([true, true]);
    // Closed (the loop stopped, or the core restarts): nothing is ready.
    ingress.closed();
    expect([ingress.webhookReady(), ingress.githubReady()]).toEqual([false, false]);
    github();
    again();
  });

  it("hands deliveries to the handler and answers 503 without one", async () => {
    const ingress = rustRelayIngress(fakeCore().request);
    const delivery: IngressDelivery = { platform: "discord", delivery: { kind: "removed" }, queued: true };
    expect(await ingress.deliver("G1", delivery)).toEqual({ status: 503 });
    const handler = vi.fn(() => Effect.succeed({ status: 200 as const }));
    ingress.handle(handler);
    expect(await ingress.deliver("G1", delivery)).toEqual({ status: 200 });
    expect(handler).toHaveBeenCalledWith("G1", delivery);
    ingress.handle(null);
    expect(await ingress.deliver("G1", delivery)).toEqual({ status: 503 });
  });
});

describe("relay deliveries between the app and the core", () => {
  it("go both ways with the body in base64", () => {
    const deliveries: IngressDelivery[] = [
      {
        platform: "slack",
        kind: "interactivity",
        retryNum: 2,
        body: new Uint8Array(Buffer.from("payload=%7B%7D")),
        queued: false,
      },
      { platform: "slack", kind: "events", retryNum: null, body: new Uint8Array(), queued: true },
      { platform: "discord", delivery: { kind: "removed" }, queued: false },
      { platform: "telegram", botId: "12", body: new Uint8Array([0, 159, 255]), linked: true, queued: true },
    ];
    for (const delivery of deliveries) expect(deliveryFromCore(deliveryForCore(delivery))).toEqual(delivery);
    // A body that is a view into a larger buffer keeps only its own bytes.
    const shared = Buffer.from("xx{}yy");
    expect(deliveryForCore({ platform: "telegram", botId: "1", body: shared.subarray(2, 4), linked: false })).toEqual({
      platform: "telegram",
      botId: "1",
      bodyBase64: "e30=",
      linked: false,
      queued: false,
    });
    expect(() => deliveryFromCore({ platform: "whatsapp" })).toThrow();
  });

  it("reads the webhook and GitHub deliveries of the core as the TypeScript ingress gives them", () => {
    const body = Buffer.from('{"a":1}');
    const generic = webhookFromCore({
      routeId: "route-1",
      deliveryId: "d-1",
      timestamp: "1700000000",
      signature: "sha256=ab",
      bodyBase64: body.toString("base64"),
    });
    expect(generic).toEqual({
      routeId: "route-1",
      deliveryId: "d-1",
      timestamp: "1700000000",
      signature: "sha256=ab",
      body: new Uint8Array(body),
    });
    expect("format" in generic).toBe(false);
    expect(
      webhookFromCore({
        routeId: "route-1",
        deliveryId: "msg_1",
        timestamp: "1700000000",
        signature: "v1,c2ln",
        bodyBase64: "",
        format: "standard-webhooks",
      }),
    ).toEqual({
      routeId: "route-1",
      deliveryId: "msg_1",
      timestamp: "1700000000",
      signature: "v1,c2ln",
      body: new Uint8Array(),
      format: "standard-webhooks",
    });
    expect(githubFromCore({ event: "push", deliveryId: "d-2", bodyBase64: body.toString("base64") })).toEqual({
      event: "push",
      deliveryId: "d-2",
      body: new Uint8Array(body),
    });
  });

  it("reads the core's answers", () => {
    expect(answerFromCore({ status: 200, contentType: "application/json", body: "{}" })).toEqual({
      status: 200,
      contentType: "application/json",
      body: "{}",
    });
    expect(answerFromCore({ status: 404 })).toEqual({ status: 404 });
    expect(answerFromCore(null)).toEqual({ status: 503 });
  });
});
