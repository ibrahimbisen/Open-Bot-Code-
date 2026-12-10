import { isMessagingDirectConnectResult, isMessagingDirectProbeResult } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import {
  MessagingDirectPlaceRequired,
  type MessagingDirectProbe,
  MessagingDirectUnavailable,
  MessagingOperationFailed,
} from "../../backend/messaging/messaging-service";
import { RustBridgeUnavailableError } from "../rust-bridge/client";
import { DirectModeError } from "../rust-bridge/messaging-direct";
import {
  connectDirect,
  type DirectMessaging,
  directFailure,
  directProbeView,
  probeDirect,
} from "./messaging-direct-results";
import { parseMessagingDirectInput } from "./messaging-inputs";

const PROBE: MessagingDirectProbe = {
  botUserId: "77",
  botName: "home_bot",
  appId: "77",
  places: [
    { id: "1", name: "Home", kind: "server" },
    { id: "2", name: "Work", kind: "server" },
  ],
  missingScopes: [],
};

function fakeMessaging(overrides: Partial<DirectMessaging> = {}): DirectMessaging {
  return {
    directModeAvailable: () => true,
    probeDirect: vi.fn(() => Effect.succeed(PROBE)),
    connectDirect: vi.fn(() => Effect.succeed({ workspaceId: "1", workspaceName: "Home", missingScopes: [] })),
    ...overrides,
  };
}

const fail = (cause: unknown) => Effect.fail(new MessagingOperationFailed({ cause }));

describe("direct mode results for the renderer", () => {
  it("gives the code of a refused token and its English detail", () => {
    expect(directFailure(new DirectModeError("invalid_token", "Discord refused the bot token."))).toEqual({
      ok: false,
      code: "invalid_token",
      message: "Discord refused the bot token.",
    });
    expect(directFailure(new MessagingDirectPlaceRequired("Pick the Discord server of the bot."))).toMatchObject({
      code: "place_required",
    });
    expect(directFailure(new MessagingDirectUnavailable("off"))).toMatchObject({ code: "unavailable" });
    expect(directFailure(new RustBridgeUnavailableError("The Rust core is not running."))).toMatchObject({
      code: "unavailable",
    });
    expect(directFailure(new Error("x".repeat(5_000)))).toEqual({
      ok: false,
      code: "failed",
      message: "x".repeat(1_000),
    });
    expect(directFailure("plain")).toEqual({ ok: false, code: "failed", message: "plain" });
  });

  it("keeps the probe within the IPC limits and drops the app id", () => {
    const view = directProbeView({
      ...PROBE,
      botName: "b".repeat(400),
      places: [
        { id: "", name: "No id", kind: "server" },
        { id: "3", name: "n".repeat(400), kind: "k".repeat(100) },
        ...Array.from({ length: 10_100 }, (_, index) => ({ id: String(index + 10), name: "Guild", kind: "server" })),
      ],
      place: { id: "3", name: "Three", kind: "server" },
      missingScopes: Array.from({ length: 40 }, (_, index) => `scope:${index}`),
    });
    expect(view).not.toHaveProperty("appId");
    expect(view.botName).toHaveLength(256);
    expect(view.places).toHaveLength(10_000);
    expect(view.places[0]).toEqual({ id: "3", name: "n".repeat(256), kind: "k".repeat(64) });
    expect(view.place).toEqual({ id: "3", name: "Three", kind: "server" });
    expect(view.missingScopes).toHaveLength(32);
    expect(isMessagingDirectProbeResult({ ok: true, probe: view })).toBe(true);
  });

  it("checks the tokens with the service and returns the probe", async () => {
    const messaging = fakeMessaging();
    const result = await probeDirect(messaging, { platform: "discord", botToken: "token", place: "1" });
    expect(messaging.probeDirect).toHaveBeenCalledWith("discord", { botToken: "token" }, "1");
    expect(result).toEqual({
      ok: true,
      probe: { botUserId: "77", botName: "home_bot", places: PROBE.places, place: null, missingScopes: [] },
    });
    expect(isMessagingDirectProbeResult(result)).toBe(true);
  });

  it("passes Slack's app token, and turns a refused token into a result", async () => {
    const messaging = fakeMessaging({
      probeDirect: vi.fn(() => fail(new DirectModeError("socket_mode_unavailable", "Socket Mode is off."))),
    });
    const result = await probeDirect(messaging, { platform: "slack", botToken: "xoxb-1", appToken: "xapp-1" });
    expect(messaging.probeDirect).toHaveBeenCalledWith("slack", { botToken: "xoxb-1", appToken: "xapp-1" }, undefined);
    expect(result).toEqual({ ok: false, code: "socket_mode_unavailable", message: "Socket Mode is off." });
    expect(isMessagingDirectProbeResult(result)).toBe(true);
  });

  it("connects, and reports a connect that needs a place", async () => {
    const messaging = fakeMessaging();
    const connected = await connectDirect(messaging, { platform: "discord", botToken: "token", place: "1" });
    expect(messaging.connectDirect).toHaveBeenCalledWith("discord", { botToken: "token" }, "1");
    expect(connected).toEqual({ ok: true, workspaceId: "1", workspaceName: "Home", missingScopes: [] });
    expect(isMessagingDirectConnectResult(connected)).toBe(true);

    const noPlace = await connectDirect(
      fakeMessaging({ connectDirect: vi.fn(() => fail(new MessagingDirectPlaceRequired("Pick the chat."))) }),
      { platform: "telegram", botToken: "1:abc" },
    );
    expect(noPlace).toEqual({ ok: false, code: "place_required", message: "Pick the chat." });
    expect(isMessagingDirectConnectResult(noPlace)).toBe(true);
  });
});

describe("parseMessagingDirectInput", () => {
  it("reads the platform, the tokens and the place", () => {
    expect(parseMessagingDirectInput({ platform: "slack", botToken: "xoxb-1", appToken: "xapp-1" })).toEqual({
      platform: "slack",
      botToken: "xoxb-1",
      appToken: "xapp-1",
    });
    expect(parseMessagingDirectInput({ platform: "telegram", botToken: "", place: "-100" })).toEqual({
      platform: "telegram",
      botToken: "",
      place: "-100",
    });
  });

  it("refuses other platforms, long tokens and wrong values", () => {
    expect(() => parseMessagingDirectInput({ platform: "whatsapp", botToken: "x" })).toThrow();
    expect(() => parseMessagingDirectInput({ platform: "discord", botToken: "x".repeat(513) })).toThrow();
    expect(() => parseMessagingDirectInput({ platform: "discord", botToken: 1 })).toThrow();
    expect(() => parseMessagingDirectInput({ platform: "discord", botToken: "x", place: "" })).toThrow();
    expect(() => parseMessagingDirectInput({ platform: "discord", botToken: "x", place: "1".repeat(65) })).toThrow();
    expect(() => parseMessagingDirectInput(null)).toThrow();
  });
});
