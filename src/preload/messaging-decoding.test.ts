import { describe, expect, it } from "vitest";
import {
  decodeDirectConnectReply,
  decodeDirectModeReply,
  decodeDirectProbeReply,
  decodeMessagingOverviewReply,
  decodeWhatsAppGroupsReply,
  decodeWhatsAppLinkStateReply,
  decodeWhatsAppOverviewReply,
} from "./messaging-decoding";

const connection = {
  workspaceId: "48600100200",
  platform: "whatsapp",
  enabled: true,
  state: "connected",
  workspaceName: "Ana (+•••••••0200)",
  botUserId: "48600100200",
  missingScopes: [],
  retryAt: null,
  credentials: "saved",
  orchestratorAgentId: null,
};
const account = {
  workspaceId: "48600100200",
  ownNumber: false,
  allowedSenders: [
    { id: "48600100300", kind: "contact", name: "Ben" },
    { id: "120363000000000000@g.us", kind: "group", name: "Team", readOnly: true },
  ],
  pendingRequests: [{ code: "ABC234", senderId: "48600100400", name: "Cara", expiresAt: "2026-10-30T12:00:00.000Z" }],
};
const overview = { connections: [connection], accounts: [account] };
const linkState = { status: "waiting", qr: "2@abc,def", code: null, workspaceId: null, error: null };

describe("WhatsApp replies from main", () => {
  it("accepts an overview, a link state and a group list", () => {
    expect(decodeWhatsAppOverviewReply(overview)).toEqual(overview);
    expect(decodeWhatsAppLinkStateReply(linkState)).toEqual(linkState);
    expect(decodeWhatsAppLinkStateReply({ ...linkState, qr: null, code: "ABCD1234" })).toMatchObject({
      code: "ABCD1234",
    });
    const groups = { groups: [{ id: "120363000000000000@g.us", name: "Team" }] };
    expect(decodeWhatsAppGroupsReply(groups)).toEqual(groups);
  });

  it.each([
    { ...overview, accounts: undefined },
    { ...overview, connections: [{ ...connection, platform: "signal" }] },
    { ...overview, accounts: [{ ...account, ownNumber: "yes" }] },
    { ...overview, accounts: [{ ...account, allowedSenders: [{ id: "+48 600", kind: "contact", name: "Ben" }] }] },
    { ...overview, accounts: [{ ...account, allowedSenders: [{ id: "48600100300", kind: "group", name: "Ben" }] }] },
    { ...overview, accounts: [{ ...account, allowedSenders: [{ id: "48600100300", kind: "channel", name: "Ben" }] }] },
    {
      ...overview,
      accounts: [
        { ...account, allowedSenders: [{ id: "48600100300", kind: "contact", name: "Ben", readOnly: "yes" }] },
      ],
    },
    { ...overview, accounts: [{ ...account, pendingRequests: [{ ...account.pendingRequests[0], code: "abc" }] }] },
    {
      ...overview,
      accounts: [{ ...account, pendingRequests: Array.from({ length: 4 }, () => account.pendingRequests[0]) }],
    },
    null,
  ])("rejects a malformed overview %#", (value) => {
    expect(() => decodeWhatsAppOverviewReply(value)).toThrow();
  });

  it.each([
    { ...linkState, status: "done" },
    { ...linkState, qr: "x".repeat(1_025) },
    { ...linkState, code: "abcd1234" },
    { ...linkState, error: "lost" },
    { ...linkState, workspaceId: "" },
    "waiting",
  ])("rejects a malformed link state %#", (value) => {
    expect(() => decodeWhatsAppLinkStateReply(value)).toThrow();
  });

  it.each([
    { groups: [{ id: "48600100300@s.whatsapp.net", name: "Ben" }] },
    { groups: [{ id: "120363000000000000@g.us", name: "x".repeat(257) }] },
    { groups: Array.from({ length: 501 }, () => ({ id: "120363000000000000@g.us", name: "Team" })) },
    {},
  ])("rejects a malformed group list %#", (value) => {
    expect(() => decodeWhatsAppGroupsReply(value)).toThrow();
  });
});

describe("direct mode replies from main", () => {
  const probe = {
    botUserId: "77",
    botName: "home_bot",
    places: [{ id: "1", name: "Home", kind: "server" }],
    place: null,
    missingScopes: ["chat:write"],
  };

  it("accepts the mode, a probe, a connect and their failures", () => {
    expect(decodeDirectModeReply({ available: true })).toEqual({ available: true });
    expect(decodeDirectProbeReply({ ok: true, probe })).toEqual({ ok: true, probe });
    const refused = { ok: false, code: "invalid_token", message: "Discord refused the bot token." };
    expect(decodeDirectProbeReply(refused)).toEqual(refused);
    const connected = { ok: true, workspaceId: "1", workspaceName: "Home", missingScopes: [] };
    expect(decodeDirectConnectReply(connected)).toEqual(connected);
    expect(decodeDirectConnectReply({ ok: false, code: "place_required", message: "" })).toMatchObject({
      code: "place_required",
    });
  });

  it("refuses unknown codes and malformed probes", () => {
    expect(() => decodeDirectModeReply({})).toThrow();
    expect(() => decodeDirectProbeReply({ ok: false, code: "nope", message: "" })).toThrow();
    expect(() =>
      decodeDirectProbeReply({ ok: true, probe: { ...probe, places: [{ id: "", name: "x", kind: "server" }] } }),
    ).toThrow();
    expect(() => decodeDirectProbeReply({ ok: true, probe: { ...probe, place: undefined } })).toThrow();
    expect(() =>
      decodeDirectConnectReply({ ok: true, workspaceId: "", workspaceName: "x", missingScopes: [] }),
    ).toThrow();
  });

  it("reads the mode of a direct connection in an overview", () => {
    const direct = {
      workspaceId: "1",
      platform: "discord",
      enabled: true,
      state: "connected",
      workspaceName: "Home",
      botUserId: "77",
      missingScopes: [],
      retryAt: null,
      credentials: "saved",
      orchestratorAgentId: null,
      mode: "direct",
    };
    expect(decodeMessagingOverviewReply({ connections: [direct] })).toEqual({ connections: [direct] });
    expect(() => decodeMessagingOverviewReply({ connections: [{ ...direct, mode: "other" }] })).toThrow();
  });
});
