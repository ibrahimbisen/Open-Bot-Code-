// The account half that SignalIngress gives the relay ingress of the Rust core (CODEBOT_RUST_MESSAGING).
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import { SignalIngress, type SignalIngressOptions } from "./signal-ingress";

function options(overrides: Partial<SignalIngressOptions> = {}): SignalIngressOptions {
  return {
    hostId: () => "h1",
    signedIn: () => true,
    issueTicket: (hostId) =>
      Effect.succeed({ ticket: `ticket-${hostId}`, signalUrl: "wss://signal.example/v1/signal" }),
    issueSlackRoute: () => Effect.succeed({ ticket: "slack-ticket", ids: ["T1"] }),
    issueDiscordRoute: () => Effect.succeed("discord-ticket"),
    issueWebhookRoute: () => Effect.succeed("webhook-ticket"),
    issueGitHubRoute: () => Effect.succeed("github-ticket"),
    ...overrides,
  };
}

describe("SignalIngress.relayAccount", () => {
  it("answers with the app's account", async () => {
    const account = new SignalIngress(options()).relayAccount();
    expect(account.host()).toEqual({ hostId: "h1", signedIn: true });
    expect(await account.ticket("h1")).toEqual({ ticket: "ticket-h1", signalUrl: "wss://signal.example/v1/signal" });
    expect(await account.slackRoute("h1")).toEqual({ ticket: "slack-ticket", ids: ["T1"] });
    expect(await account.discordRoute("h1")).toBe("discord-ticket");
    // No Telegram route, no queue key and no proxy settings in the options.
    expect(await account.telegramRoute("h1")).toBeNull();
    expect(await account.queueKey()).toBeNull();
    expect(await account.openQueued("h1", "sealed")).toBeNull();
    expect(await account.resolveProxy("https://signal.example/v1/signal")).toBe("DIRECT");
  });

  it("answers null for a Telegram route the account cannot issue now", async () => {
    const account = new SignalIngress(
      options({
        issueTelegramRoute: () => Effect.die(new Error("not now")),
        resolveProxy: () => Effect.succeed("PROXY proxy.example:8080"),
      }),
    ).relayAccount();
    expect(await account.telegramRoute("h1")).toBeNull();
    expect(await account.resolveProxy("https://signal.example/v1/signal")).toBe("PROXY proxy.example:8080");
  });

  it("tells the Rust relay each time the app opens its ingress again, until it lets go", () => {
    const ingress = new SignalIngress(options());
    const listener = vi.fn();
    const stop = ingress.relayAccount().onReconnect?.(listener);
    // Nothing holds this socket (no webhooks, no GitHub): the Rust one is told all the same.
    ingress.reconnect();
    expect(listener).toHaveBeenCalledTimes(1);
    stop?.();
    ingress.reconnect();
    expect(listener).toHaveBeenCalledTimes(1);
  });
});
