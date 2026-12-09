// Records the websocket client event codecs into crates/team/tests/fixtures/client-events.json.
// Run: bun crates/team/tests/ts/record-client-events.ts
import { join } from "node:path";
import {
  decodeTeamProtocolV1CurrentClientEvent,
  encodeTeamProtocolV1CurrentClientEvent,
} from "../../../../packages/contracts/src/team-protocol/v1-adapter";
import { decodeTeamProtocolV1ClientEvent, encodeTeamProtocolV1ClientEvent } from "../../../../packages/contracts/src/team-protocol/v1";
import {
  decodeTeamProtocolProviderAwareClientEvent,
  encodeTeamProtocolProviderAwareClientEvent,
} from "../../../../packages/contracts/src/team-protocol/provider-aware-codec";

const longName = `a${"b".repeat(63)}`;
const values: unknown[] = [
  null, 7, "x", true, [], [{ type: "runtime-snapshot-request" }], {}, { type: 5 }, { type: "nope" },
  { type: "runtime-snapshot-request" }, { type: "runtime-snapshot-request", extra: 1 },
  { type: "agent-event-scope" }, { type: "agent-event-scope", includeConversations: "yes" },
  { type: "agent-event-scope", includeConversations: true },
  { type: "agent-event-scope", includeConversations: false, capabilities: [] },
  { type: "agent-event-scope", includeConversations: true, capabilities: ["a", "b-c", "x1-y2"] },
  { type: "agent-event-scope", includeConversations: true, capabilities: null },
  { type: "agent-event-scope", includeConversations: true, capabilities: "a" },
  { type: "agent-event-scope", includeConversations: true, capabilities: [1] },
  { type: "agent-event-scope", includeConversations: true, capabilities: ["A"] },
  { type: "agent-event-scope", includeConversations: true, capabilities: [""] },
  { type: "agent-event-scope", includeConversations: true, capabilities: ["a--b"] },
  { type: "agent-event-scope", includeConversations: true, capabilities: ["a-"] },
  { type: "agent-event-scope", includeConversations: true, capabilities: ["1a"] },
  { type: "agent-event-scope", includeConversations: true, capabilities: [longName] },
  { type: "agent-event-scope", includeConversations: true, capabilities: [`${longName}c`] },
  { type: "agent-event-scope", includeConversations: true, capabilities: ["é"] },
  { type: "agent-event-scope", includeConversations: true, capabilities: ["a", "a"] },
  { type: "team-typing" }, { type: "team-typing", typing: true }, { type: "team-typing", botId: null },
  { type: "team-typing", botId: null, typing: true }, { type: "team-typing", botId: "bot-1", typing: false },
  { type: "team-typing", botId: 5, typing: true }, { type: "team-typing", botId: "", typing: true },
  { type: "team-typing", botId: "b", typing: "true" }, { type: "team-typing", agentId: "b", typing: true },
  { type: "team-direct-typing" }, { type: "team-direct-typing", recipientMemberId: "m", typing: true },
  { type: "team-direct-typing", recipientMemberId: "m" }, { type: "team-direct-typing", recipientMemberId: 4, typing: true },
  { type: "team-direct-typing", recipientMemberId: "", typing: false },
];
const run = (fn: () => unknown) => {
  try {
    const out = fn();
    return { ok: typeof out === "string" ? out : JSON.stringify(out) };
  } catch (error) {
    return { error: error instanceof Error ? error.message : String(error) };
  }
};
const currentTyping = [
  { type: "team-typing", agentId: null, typing: true }, { type: "team-typing", agentId: "a1", typing: false },
  { type: "runtime-snapshot-request" }, { type: "agent-event-scope", includeConversations: true, capabilities: ["x-y"] },
  { type: "team-direct-typing", recipientMemberId: "m1", typing: true },
];
const cases = values.map((value) => ({
  value,
  v1: run(() => decodeTeamProtocolV1ClientEvent(value)),
  providerAware: run(() => decodeTeamProtocolProviderAwareClientEvent(value)),
  current: run(() => decodeTeamProtocolV1CurrentClientEvent(value)),
}));
const encodes = [
  ...cases.flatMap((c) => (c.v1.ok ? [JSON.parse(c.v1.ok)] : [])).map((event) => ({
    form: "wire",
    event,
    v1: run(() => encodeTeamProtocolV1ClientEvent(event)),
    providerAware: run(() => encodeTeamProtocolProviderAwareClientEvent(event)),
  })),
  ...currentTyping.map((event) => ({
    form: "current",
    event,
    current: run(() => encodeTeamProtocolV1CurrentClientEvent(event as never)),
  })),
];
await Bun.write(join(import.meta.dir, "../fixtures/client-events.json"), JSON.stringify({ cases, encodes }));
console.log(cases.length, "decode cases,", encodes.length, "encode cases");
