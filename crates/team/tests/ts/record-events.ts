// Records the event codecs into crates/team/tests/fixtures/adapter-events.json.
// Run: NOPAD=1 MAX=40 bun crates/team/tests/ts/record-events.ts
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { optionalTeamEvent, optionalTeamEventToCurrent } from "../../../../packages/contracts/src/team-protocol/optional-events";
import { record, save, type FnTable } from "./adapter-lib";
import type { Sample } from "./adapter-samples";

const T = "2026-08-30T10:00:00.000Z";
const J = (v: unknown) => JSON.stringify(v);
const S: Sample[] = [];
const ev = (value: unknown) => S.push({ id: `event ${(value as any).type} #${S.length}`, method: "EVENT", path: "/event", kind: "res", status: 200, value });

const fixture = JSON.parse(readFileSync(join(import.meta.dir, "..", "fixtures", "wire-conversation.json"), "utf8"))["/v1/agent-tasks/read"];
const accepted = fixture.response.find((c: any) => (c.status ?? 200) < 400 && c.result.text);
void accepted;
const snapshot = { agentId: "a1", threadId: "th1", activeTurnId: null, revision: 2, messages: [{ id: "m1", turnId: "u1", author: "assistant", text: "Hello @[Bob](agent:a2)", createdAt: T, status: "completed", itemType: "message", source: "agent" }, { id: "m2", author: "user", text: "ok", createdAt: T, status: "completed" }] };

ev({ type: "agent-access-changed", revision: 4 });
ev({ type: "agent-colors-changed", agents: [{ agentId: "a1", color: "#a1b2c3" }] });
ev({ type: "hidden-agents-changed", agents: [{ agentId: "a1", hiddenAt: T }] });
ev({ type: "agent-notification-levels-changed", server: "needs-me", agents: [{ agentId: "a1", level: "all" }] });
ev({ type: "agent-notification-levels-changed", server: null, agents: [] });
ev({ type: "agent-session-settings-changed", agentId: "a1" });
ev({ type: "chat-colors-changed", agents: [{ agentId: "a1", color: "#a1b2c3" }], members: [{ memberId: "m1", color: "#000000" }] });
ev({ type: "client-browser-command", id: "c1", agentId: "a1", agentName: "Bot", command: { kind: "open", url: "https://example.com/x" } });
ev({ type: "client-browser-command", id: "c1", agentId: "a1", agentName: "Bot", command: { kind: "navigate", tabId: "t-1", url: "http://example.com" } });
ev({ type: "client-browser-command", id: "c1", agentId: "a1", agentName: "Bot", command: { kind: "navigate", tabId: "t-1", direction: "back" } });
ev({ type: "client-browser-command", id: "c1", agentId: "a1", agentName: "Bot", command: { kind: "snapshot", tabId: "t1" } });
ev({ type: "client-browser-command", id: "c1", agentId: "a1", agentName: "Bot", command: { kind: "click", tabId: "t1", target: { ref: "e3" } } });
ev({ type: "client-browser-command", id: "c1", agentId: "a1", agentName: "Bot", command: { kind: "click", tabId: "t1", target: { x: 3, y: 4.5 } } });
ev({ type: "client-browser-command", id: "c1", agentId: "a1", agentName: "Bot", command: { kind: "type", tabId: "t1", target: { css: "input" }, text: "hello", submit: true } });
ev({ type: "client-browser-command", id: "c1", agentId: "a1", agentName: "Bot", command: { kind: "press", tabId: "t1", key: "Enter" } });
ev({ type: "client-browser-command", id: "c1", agentId: "a1", agentName: "Bot", command: { kind: "scroll", tabId: "t1", deltaX: 0, deltaY: -200.5 } });
ev({ type: "client-browser-command", id: "c1", agentId: "a1", agentName: "Bot", command: { kind: "wait_for", tabId: "t1", text: "Done" } });
ev({ type: "client-browser-command", id: "c1", agentId: "a1", agentName: "Bot", command: { kind: "wait_for", tabId: "t1", ms: 500 } });
ev({ type: "browser-http-sign-in-changed", tabs: [{ tabId: "t1", origin: "https://example.com", refused: false }] });
ev({ type: "browser-page-state-changed", tabs: [{ tabId: "t1", canGoBack: true, canGoForward: false }] });
ev({ type: "browser-permissions-changed", requests: [{ tabId: "t1", id: "p1", origin: "https://example.com", permission: "geolocation" }] });
ev({ type: "browser-profiles-changed" });
ev({ type: "browser-user-control-changed", tabIds: ["t1", "t2"] });
const task = { id: "t1", agentId: "a1", threadId: "th1", origin: "user", title: "Do", state: "running", outcome: null, hold: null, activeTurnId: "u1", progress: "half", error: null, queuedMessages: [{ deliveryId: "d1", text: "q", createdAt: T }], createdAt: T, updatedAt: T, closedAt: null };
ev({ type: "agent-tasks-changed", snapshot: { agentId: "a1", tasks: [task, { ...task, id: "t2", state: "closed", outcome: "completed", hold: "one-turn", closedAt: T }], limit: 2 } });
const CONVERSATION_ONLY = S.length;
ev({ type: "agent-task-conversation", taskId: "t1", snapshot });
ev({ type: "agent-task-conversation-delta", taskId: "t1", agentId: "a1", threadId: "th1", turnId: "u1", messageId: "m1", delta: "hi", createdAt: T, revision: 3 });
ev({ type: "channels-changed", channelId: "c1", revision: 7 });
ev({ type: "channel-memories-changed", channelId: "c1" });
ev({ type: "channel-routines-changed", channelId: "c1" });
ev({ type: "host-appearance", serverId: "s1", appearance: { shape: "nuage", color: "#112233" } });
ev({ type: "host-appearance", serverId: "s1", appearance: { shape: "cercle", color: null } });
ev({ type: "host-appearance", serverId: "s1", appearance: null });
ev({ type: "host-restart", state: "waiting", version: "1.2.3" });
ev({ type: "host-restart", state: "none", version: null });
ev({ type: "host-turn-limits-changed" });
ev({ type: "leftover-reminder", kind: "job-ask", provider: "codex", leftPercent: 42.5, resetsAt: 1700000000, job: "Do it" });
ev({ type: "leftover-reminder", kind: "reminder", provider: "claude", leftPercent: 5, resetsAt: null });
ev({ type: "library-folders-changed" });
ev({ type: "live-voice", kind: "transcript", sessionId: "s1", role: "user", text: "hey", final: true });
ev({ type: "live-voice", kind: "ended", sessionId: "s1", error: null });
ev({ type: "live-voice", kind: "ended", sessionId: "s1", error: "boom" });
ev({ type: "machine-alert", alertId: "al1", metric: "disk", percent: 91, level: 90 });
ev({ type: "message-pins-changed", agentId: "a1" });
ev({ type: "codebot-credits-changed" });
ev({ type: "sidebar-pins-changed", items: [{ kind: "agent", id: "a1" }, { kind: "channel", id: "c1" }], updatedAt: T });
ev({ type: "sidebar-pins-changed", items: [], updatedAt: null });
const layout = { revision: 2, sections: [{ id: "s1", name: "Work" }, { id: "s2", name: "Sub", parentId: "s1" }], order: ["people", "s1", "s2", "unassigned"], agentAssignments: { a1: "s1" }, agentOrder: ["a1"] };
ev({ type: "sidebar-folders-changed", layout });
ev({ type: "skills-changed", agentId: "a1" });
ev({ type: "quiet-turn-completed", agentId: "a1", threadId: "th1", turnId: "u1", status: "completed", origin: "routine" });
ev({ type: "quiet-turn-completed", agentId: "a1", threadId: "th1", turnId: "u1", status: "completed" });
ev({ type: "routine-flows-changed", agentId: "a1" });
ev({ type: "usage-credits-changed" });
ev({ type: "vault-changed" });
ev({ type: "workflows-changed", workflowId: "w1" });
ev({ type: "workflow-folders-changed" });
ev({ type: "crm-changed" });

const table: FnTable = {
  toWire: (_sample, value) => J(value),
  c: { req: {}, res: {} },
  w: { req: {}, res: {} },
};
table.c.res["ev.opt"] = (_s, v) => J(optionalTeamEvent(v));
table.c.res["ev.optUi"] = (_s, v) => J(optionalTeamEvent(v, { agentTaskUiBlocks: true }));
table.c.res["ev.optCur"] = (_s, v) => {
  const event = optionalTeamEvent(v);
  return J(event ? optionalTeamEventToCurrent(event) : null);
};
// The conversation event runs the real isConversationSnapshot (not ported yet): only the unchanged sample is recorded.
const conversation = S.splice(CONVERSATION_ONLY, 1);
const out = record(table, Number(process.env.MAX ?? 40), S);
const one = record(table, 1, conversation);
const offset = out.samples.length;
out.samples.push(...one.samples);
out.cases.push(...one.cases.filter((c: any) => c.p.length === 0 && c.set === undefined && !c.del).map((c: any) => ({ ...c, s: c.s + offset })));
out.failedBases.push(...one.failedBases);
save(join(import.meta.dir, "..", "fixtures", "adapter-events.json"), { samples: out.samples, cases: out.cases });
console.log("event samples", out.samples.length, "cases", out.cases.length);
for (const failed of out.failedBases.slice(0, 100)) console.log("BASE FAILS", failed);
