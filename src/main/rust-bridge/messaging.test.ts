// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the fake client returns canned JSON for typed wrappers.
import { describe, expect, it, vi } from "vitest";
import { messagingApi, rustMessagingEnabled } from "./messaging";

describe("rustMessagingEnabled", () => {
  it("is off unless the flag is set", () => {
    expect(rustMessagingEnabled({})).toBe(false);
    expect(rustMessagingEnabled({ CODEBOT_RUST_MESSAGING: "0" })).toBe(false);
    expect(rustMessagingEnabled({ CODEBOT_RUST_MESSAGING: "1" })).toBe(true);
    expect(rustMessagingEnabled({ CODEBOT_RUST_MESSAGING: " ON " })).toBe(true);
    expect(rustMessagingEnabled({ CODEBOT_RUST_MESSAGING: "true" })).toBe(true);
  });
});

describe("messagingApi", () => {
  it("sends each wrapper to its method with the params the Rust dispatch reads", async () => {
    const request = vi.fn(async () => null);
    const api = messagingApi({ request } as never);
    await api.chunks("a", 10);
    await api.slack.mrkdwn("**b**", true);
    await api.slack.inboundMessage({ team_id: "T" }, "T", "U");
    await api.telegram.html("@1", { "1": "Ann" });
    await api.discord.inboundAction({ customId: "codebot:stop:t" });
    expect(request.mock.calls).toEqual([
      ["messaging:text.chunks", { text: "a", limit: 10 }],
      ["messaging:slack.mrkdwn", { text: "**b**", userMentions: true }],
      ["messaging:slack.inboundMessage", { payload: { team_id: "T" }, workspaceId: "T", botUserId: "U" }],
      ["messaging:telegram.html", { text: "@1", names: { "1": "Ann" } }],
      ["messaging:discord.inboundAction", { interaction: { customId: "codebot:stop:t" } }],
    ]);
  });
});
