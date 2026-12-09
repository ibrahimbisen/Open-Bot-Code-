// Valid current-shape events (one or more per event type) shared by the event recorders.
import { SAMPLES, T, type Sample } from "./adapter-samples";

const of = (method: string, path: string) => {
  const found = SAMPLES.find((s) => s.method === method && s.path === path && s.kind === "res" && s.status === 200 && s.value !== null);
  if (!found) throw new Error(`no sample ${method} ${path}`);
  return found.value as any;
};
const A = "/v1/agents/agent-1";
export const S: Sample[] = [];
const ev = (value: any) => S.push({ id: `event ${value.type} #${S.length}`, method: "EVENT", path: "/event", kind: "res", status: 200, value });
const question = { id: "a", header: "H", question: "Q?", isSecret: false, options: [{ label: "L", description: "D" }] };
const approval = { requestId: 7, agentId: "agent-1", threadId: "th1", turnId: "t1", kind: "command", command: "ls", cwd: "/w", reason: "r", grantRoot: null, permissions: { fileSystem: { read: ["/a"], write: [] }, network: true } };
const runtime = {
  agents: [{ id: "agent-1", name: "Bot", notifications: true, preview: "hi", updatedAt: T, avatarSeed: "seed:1", avatarHue: 30, avatarUrl: null }],
  activeTurns: [{ agentId: "agent-1", threadId: "th1", turnId: "t1" }],
  work: [{ id: "w1", agentId: "agent-1", turnId: null, status: "running", text: "x", error: null }],
  latestMessages: [{ agentId: "agent-1", id: "m1", text: "t", createdAt: T }],
  attentionComplete: true,
  pendingPrompts: [{ requestId: "q1", agentId: "agent-1", threadId: "th1", turnId: "t1", questions: [question] }],
  pendingApprovals: [{ ...approval, truncated: false }],
  pendingBrowserTakeovers: [],
  failedTurns: [{ agentId: "agent-1", turnId: "t2" }],
};
const member = of("GET", "/v1/me");
const presence = of("GET", "/v1/team/presence");
const direct = { id: "dm1", threadId: "dt1", senderMemberId: "m1", recipientMemberId: "m2", text: "hi", createdAt: T, sequence: 4 };

ev({ type: "status", status: of("GET", "/v1/agents/status") });
ev({ type: "usage-changed", usage: of("GET", "/v1/agents/usage") });
ev({ type: "agents-changed", agents: [of("GET", "/v1/agents")[0]] });
ev({ type: "memories-changed", agentId: "agent-1" });
ev({ type: "routines-changed", agentId: "agent-1" });
ev({ type: "sidebar-layout-changed", layout: of("GET", "/v1/sidebar-layout") });
ev({ type: "conversation", snapshot: of("GET", `${A}/conversation`) });
ev({ type: "conversation-invalidated", agentId: "agent-1", revision: 4 });
ev({ type: "conversation-page", page: of("GET", `${A}/conversation-page`) });
ev({ type: "conversation-delta", agentId: "agent-1", threadId: "th1", turnId: "t1", messageId: "m1", delta: "d", createdAt: T, revision: 3 });
ev({ type: "queue-invalidated", agentId: "agent-1" });
ev({ type: "queue-changed", snapshot: of("GET", `${A}/queue`) });
ev({ type: "turn-started", agentId: "agent-1", threadId: "th1", turnId: "t1", origin: "agent" });
ev({ type: "turn-completed", agentId: "agent-1", threadId: "th1", turnId: "t1", status: "completed" });
ev({ type: "prompt", requestId: "q1", agentId: "agent-1", threadId: "th1", turnId: "t1", questions: [question] });
ev({ type: "agent-input-resolved", kind: "approval", requestId: 7, agentId: "agent-1" });
ev({ type: "browser-takeover-requested", request: { requestId: "r1", agentId: "agent-1", threadId: "th1", turnId: "t1", tabId: "tab1" } });
ev({ type: "browser-takeover-resolved", requestId: 3, agentId: "agent-1" });
ev({ type: "approval", approval });
ev({ type: "runtime-snapshot", snapshot: runtime });
ev({ type: "browser-changed", tabs: of("GET", "/v1/browser/tabs"), activeTabId: "tab1" });
ev({ type: "browser-control-changed", state: of("GET", "/v1/browser/control") });
ev({ type: "error", agentId: "agent-1", code: "boom", message: "failed" });
ev({ type: "team-identity", serverId: "s1", serverName: "Host", logoVersion: null });
ev({ type: "team-presence", snapshot: presence });
ev({ type: "team-direct-message", message: direct, memberIds: ["m1", "m2"] });
ev({ type: "team-direct-typing", senderMemberId: "m1", recipientMemberId: "m2", typing: true });
ev({ type: "something-new", x: 1 });

