// Valid sample bodies (current shape: agent keys, semantic chat tags) of the core Team routes. The adapter recorders
// mutate them and compare the Rust adapters with what the TypeScript adapters answer.
export interface Sample {
  id: string;
  method: string;
  path: string;
  kind: "req" | "res";
  status: number;
  value: unknown;
}

export const T = "2026-08-30T10:00:00.000Z";
export const A = "/v1/agents/agent-1";
export const SAMPLES: Sample[] = [];
const req = (method: string, path: string, value: unknown) =>
  SAMPLES.push({ id: `req ${method} ${path} #${SAMPLES.length}`, method, path, kind: "req", status: 200, value });
const res = (method: string, path: string, value: unknown, status = 200) =>
  SAMPLES.push({ id: `res ${method} ${path} ${status} #${SAMPLES.length}`, method, path, kind: "res", status, value });

const member = { id: "m1", username: "ann", email: "ann@example.com", name: "Ann", avatarUrl: "https://example.com/a.png", role: "admin", createdAt: T, disabled: false };
export const attachment = { id: "att1", name: "a.png", size: 12, kind: "image", mimeType: "image/png", previewKind: "image", previewUrl: null };
export const bot = {
  id: "agent-1", provider: "codex", name: "Bot", title: "Helper", description: "d", notifications: true, model: "gpt-5.1",
  reasoningEffort: "high", threadId: "th1", workspacePath: "/w", preview: "hi @[Bob](agent:a2)", updatedAt: T,
  avatarSeed: "seed:1", avatarHue: 30, avatarUrl: null,
  marketplaceSource: { listingId: "l1", versionId: "v1", version: 2, skillIds: ["s1"], routineIds: ["r1"] },
};
export const delivery = { id: "d1", status: "queued", position: 1 };
export const message = {
  id: "msg1", turnId: "t1", author: "assistant", text: "Hello @[Bob](agent:a2) and @[Docs](skill:s1) and @[x](mcp:m)\n@[line](quote:q1)\nafter",
  createdAt: T, status: "completed", itemType: "message", source: "agent", senderAgentId: "agent-2", replyToMessageId: "msg0",
  attachments: [attachment], imageGeneration: { prompt: "p", resolution: "1024", aspectRatio: "square", error: "e" }, delivery,
  exchange: { direction: "incoming", messageId: "msg1", senderAgentId: "agent-2", recipientAgentIds: ["agent-1"], replyToMessageId: null, deliveries: [{ id: "d1", recipientAgentId: "agent-1", status: "running", position: null, error: null }] },
  reaction: "x", reactions: [{ emoji: "ok", actor: { kind: "agent", agentId: "agent-2" } }, { emoji: "up", actor: { kind: "user" } }],
  routine: { routineId: "r1", runId: "run1", name: "Daily", scheduledFor: T },
  questionPrompt: { requestId: "q1", questions: [{ id: "a", header: "H", question: "Q?", isSecret: false, options: [{ label: "L", description: "D" }] }, { id: "b", header: "H", question: "Q?", isSecret: true, options: null }], resolution: { status: "answered", responses: { a: { status: "answered", answers: ["L"] }, b: { status: "skipped" } } } },
};
export const readState = { unreadCount: 2, firstUnreadMessageId: "msg1", throughMessageId: null };
export const queueDelivery = {
  id: "d1", messageId: "msg1", recipientAgentId: "agent-1", sender: { kind: "routine", routineId: "r1", runId: "run1", routineName: "Daily", scheduledFor: T },
  text: "go @[Bob](agent:a2)", attachments: [attachment], replyToMessageId: null, status: "queued", position: 1, turnId: null, error: null, createdAt: T,
};
const directMessage = { id: "dm1", threadId: "dt1", senderMemberId: "m1", recipientMemberId: "m2", text: "hi", createdAt: T, sequence: 4 };
const schedules = [
  { kind: "hourly", minute: 5 }, { kind: "daily", time: "09:30" }, { kind: "weekdays", time: "23:59" }, { kind: "weekly", weekday: 3, time: "00:00" },
  { kind: "monthly", day: 31, time: "12:00" }, { kind: "interval", amount: 5, unit: "hours", anchorAt: T },
  { kind: "advanced", months: [1, 12], days: { kind: "every-day" }, time: { kind: "at-time", time: "10:10" } },
  { kind: "advanced", months: [2], days: { kind: "days-of-week", days: [0, 6] }, time: { kind: "every", amount: 3, unit: "minutes" } },
  { kind: "advanced", months: [3], days: { kind: "days-of-month", days: [1, 31] }, time: { kind: "at-time", time: "01:01" } },
  { kind: "custom", expression: "*/5 * * * *" },
];
const routine = (schedule: unknown) => ({
  id: "r1", agentId: "agent-1", name: "Daily", instruction: "do it @[Bob](agent:a2)", active: true, timezone: "UTC",
  trigger: { id: "tr1", routineId: "r1", schedule, nextRunAt: T, createdAt: T, updatedAt: T }, createdAt: T, updatedAt: T,
});
const run = { id: "run1", routineId: "r1", agentId: "agent-1", triggerId: null, kind: "manual", scheduledFor: T, routineName: "Daily", instruction: "i", deliveryId: "d1", status: "needs-attention", error: null, createdAt: T, updatedAt: T };
const display = { id: "disp1", label: "Main", width: 1920, height: 1080, primary: true };
export const sidebar = { revision: 3, sections: [{ id: "s1", name: "Work" }], order: ["s1"], agentAssignments: { "agent-1": "s1" }, agentOrder: ["agent-1", "agent-2"] };
export const tab = { id: "tab1", title: "T", url: "https://example.com", loading: false, ownerThreadId: "th1", ownerAgentId: "agent-1" };

// ---- requests
req("POST", "/v1/invitations/preview", { inviteToken: "tok" });
req("POST", "/v1/join", { inviteToken: "tok", username: "ann", password: "secret" });
req("POST", "/v1/join/account", { inviteToken: "tok", accountTicket: "tk" });
req("POST", "/v1/auth/login", { username: "ann", password: "secret" });
req("POST", "/v1/auth/account", { accountTicket: "tk" });
req("POST", "/v1/auth/password", { currentPassword: "a", newPassword: "b" });
req("POST", "/v1/remote-screen/sessions", {});
req("PUT", "/v1/remote-screen/display", { displayId: "d1" });
req("POST", "/v1/direct/messages", { memberId: "m2", text: "hello", clientMessageId: "c1" });
req("POST", "/v1/direct/conversations/dt1/read", { throughSequence: 3 });
req("POST", "/v1/browser/open", { url: "https://example.com/x?y=1", ownerThreadId: "th1", ownerAgentId: null, focus: true });
req("POST", "/v1/browser/activate", { tabId: "tab1" });
req("POST", "/v1/browser/navigate", { tabId: "tab1", direction: "back" });
req("POST", "/v1/browser/reload", { tabId: "tab1" });
req("POST", "/v1/browser/close", { tabId: "tab1" });
req("POST", "/v1/browser/preview", { tabId: "tab1" });
req("POST", "/v1/browser/visible", { visible: true, bounds: { x: 1, y: 2.5, width: 300, height: 200 } });
req("PATCH", "/v1/team/members/m1", { role: "admin", disabled: false });
req("POST", "/v1/team/invites", { role: "member", email: "b@example.com" });
req("POST", "/v1/sidebar-layout/actions", { type: "create", name: "Work", agentId: "agent-1" });
req("POST", "/v1/sidebar-layout/actions", { type: "rename", sectionId: "s1", name: "W" });
req("POST", "/v1/sidebar-layout/actions", { type: "delete", sectionId: "s1" });
req("POST", "/v1/sidebar-layout/actions", { type: "move", sectionId: "s1", direction: "up", steps: 2 });
req("POST", "/v1/sidebar-layout/actions", { type: "assign", agentId: "agent-1", sectionId: null });
req("POST", "/v1/sidebar-layout/actions", { type: "move-agent", agentId: "agent-1", sectionId: "s1", beforeAgentId: null });
req("POST", "/v1/agents", { name: "Bot", description: "d", avatarSeed: "seed", avatarHue: null, initialMessage: "hi @[Bob](agent:a2)" });
req("PATCH", A, { name: "Bot", title: "T", description: "d", notifications: false, provider: "claude", model: "opus-4", reasoningEffort: "max", avatarSeed: "s", avatarHue: 320 });
req("POST", `${A}/memories`, { text: "remember @[Bob](agent:a2)" });
req("PATCH", `${A}/memories/mem1`, { text: "x" });
for (const schedule of schedules) {
  req("POST", `${A}/routines`, { agentId: "agent-1", name: "Daily", instruction: "i", active: true, timezone: "UTC", schedule });
}
req("PATCH", `${A}/routines/r1`, { agentId: "agent-1", routineId: "r1", name: "Daily", instruction: "i", active: false, timezone: "UTC", schedule: schedules[5] });
req("POST", `${A}/conversation/read`, { throughMessageId: "msg1" });
req("POST", `${A}/messages`, { text: "go @[Bob](agent:a2) @[Docs](skill:s1)\n\n@[a\nb](quote+uri:q%201)\nrest @[%E2%9C%93](tab+uri:t%2F1)", attachmentDraftIds: ["att1"], replyToMessageId: "msg0" });
req("POST", `${A}/failures/acknowledge`, { turnId: "t1" });
req("POST", `${A}/reactions`, { messageId: "msg1", emoji: "ok" });
req("POST", `${A}/queue/cancel`, { deliveryId: "d1" });
req("POST", `${A}/queue/steer`, { deliveryId: "d1", expectedTurnId: "t1" });
req("POST", `${A}/queue/update`, { deliveryId: "d1", text: "t", keepAttachmentIds: ["a"], attachmentDraftIds: [] });
req("POST", `${A}/queue/reorder`, { deliveryIds: ["d1", "d2"] });
req("POST", `${A}/interrupt`, { turnId: "t1" });
req("POST", "/v1/prompts/respond", { requestId: "q1", answers: { a: ["L"], b: [] } });
req("POST", "/v1/approvals/respond", { requestId: 7, decision: "accept" });
req("POST", "/v1/browser-takeovers/respond", { requestId: "r", decision: "cancel" });

// ---- responses
res("GET", "/v1/compatibility", { appVersion: "1.2.3", protocol: { minimum: 1, maximum: 1 }, capabilities: ["team-members", "agents"] });
res("GET", "/v1/identity", { serverId: "srv1", serverName: "Host", fingerprint: "ab:cd", publicKey: "pk", enabledOnLaunch: true, logoVersion: null, challenge: "c", signature: "s" });
res("GET", "/v1/identity", null);
res("POST", "/v1/invitations/preview", { role: "member", expiresAt: T, emailBound: false });
for (const path of ["/v1/join", "/v1/join/account", "/v1/auth/login", "/v1/auth/account"]) {
  res("POST", path, { member, sessionToken: "tok", sessionExpiresAt: T });
}
res("GET", "/v1/me", member);
res("PATCH", "/v1/team/members/m1", member);
res("GET", "/v1/team/presence", { serverId: "srv1", members: [{ ...member, online: true, typingAgentId: "agent-1" }, { ...member, avatarUrl: undefined, online: false, typingAgentId: null }], updatedAt: T });
res("GET", "/v1/remote-screen/capabilities", { ready: true, platform: "darwin", unattended: false, runtime: "sunshine-moonlight", protocolVersion: 2, displays: [display], selectedDisplayId: "disp1", activeSessions: 0, maxSessions: 2 });
res("POST", "/v1/remote-screen/sessions", { id: "rs1", serverId: "srv1", viewerUrl: "https://example.com/v", viewerGrant: "g", displays: [display], selectedDisplayId: null, phase: "connected", transport: "p2p", errorCode: null, message: null, createdAt: T, grantExpiresAt: T });
res("GET", "/v1/direct/threads", [{ threadId: "dt1", otherMemberId: "m2", lastMessage: directMessage, unreadCount: 1, updatedAt: T }]);
res("POST", "/v1/direct/messages", directMessage);
res("GET", "/v1/direct/conversations/dt1", { threadId: "dt1", otherMemberId: "m2", messages: [directMessage], revision: 2, readState: { unreadCount: 1, firstUnreadMessageId: "dm1", throughSequence: 3 } });
res("GET", "/v1/direct/conversations/dt1/page", { threadId: "dt1", otherMemberId: "m2", messages: [directMessage], revision: 2, pageInfo: { hasOlder: true, olderCursor: "c1" }, readState: { unreadCount: 0, firstUnreadMessageId: null, throughSequence: 4 } });
res("POST", "/v1/direct/conversations/dt1/read", { unreadCount: 0, firstUnreadMessageId: null, throughSequence: 4 });
res("GET", "/v1/browser/tabs", [tab]);
res("GET", "/v1/browser/control", { sessions: [{ id: "bs1", threadId: "th1", turnId: "t1", callId: "c1", tabId: null, action: "click", phase: "acting", startedAt: T }] });
res("POST", "/v1/browser/open", tab);
res("POST", "/v1/browser/preview", { dataUrl: "data:image/jpeg;base64,AAAA==", width: 960, height: 600 });
res("POST", "/v1/attachments", attachment);
res("GET", "/v1/team/members", [member]);
res("POST", "/v1/team/invites", { id: "i1", role: "member", expiresAt: T, usedAt: null, inviteUrl: "https://example.com/i", email: null });
res("GET", "/v1/team/invites", [{ id: "i1", role: "admin", expiresAt: T, usedAt: T, email: "x@example.com" }]);
res("GET", "/v1/team/sessions", [{ id: "s1", memberId: "m1", username: "ann", createdAt: T, expiresAt: T }]);
res("GET", "/v1/agents/status", { phase: "ready", cliVersion: "1.0", auth: { kind: "claude", email: null }, providers: [{ id: "codex", state: "available", version: null, message: null, email: "e@x.com", connectionState: "connecting", checkError: null }], capabilities: { chat: "ready", browser: "setup-required", computerUse: "unavailable" }, message: null, fullAccess: true });
res("GET", "/v1/agents/status", { phase: "idle", cliVersion: null, auth: { kind: "unsupported", accountType: "x" }, capabilities: { chat: "ready", browser: "ready", computerUse: "ready" }, message: "m", fullAccess: true });
res("GET", "/v1/sidebar-layout", sidebar);
res("POST", "/v1/sidebar-layout/actions", sidebar);
res("GET", "/v1/agents/usage", { limits: [{ id: "codex", primary: { usedPercent: 12.5, windowDurationMins: 300, resetsAt: 1.8e9 }, secondary: null }] });
res("GET", "/v1/agents/models", [{ provider: "codex", id: "gpt-5", name: "GPT", description: "d", defaultReasoningEffort: "medium", supportedReasoningEfforts: ["low", "high"] }]);
res("GET", "/v1/agents", [bot]);
res("POST", "/v1/agents", bot);
res("PATCH", A, bot);
res("PUT", `${A}/avatar`, bot);
res("DELETE", `${A}/avatar`, bot);
res("GET", "/v1/agents/conversation-reads", { "agent-1": readState, "agent-2": { unreadCount: 0, firstUnreadMessageId: null, throughMessageId: "m" } });
res("GET", `${A}/memories`, [{ id: "mem1", agentId: "agent-1", text: "t", origin: "manual", sourceTurnId: null, createdAt: T, updatedAt: T }]);
res("POST", `${A}/memories`, { id: "mem1", agentId: "agent-1", text: "t", origin: "automatic", sourceTurnId: "t1", createdAt: T, updatedAt: T });
res("PATCH", `${A}/memories/mem1`, { id: "mem1", agentId: "agent-1", text: "t", origin: "automatic", sourceTurnId: "t1", createdAt: T, updatedAt: T });
res("GET", `${A}/routines`, schedules.map(routine));
res("POST", `${A}/routines`, routine(schedules[1]));
res("PATCH", `${A}/routines/r1`, routine(schedules[6]));
res("POST", `${A}/routines/r1/test`, run);
res("GET", `${A}/routines/r1/runs`, [run]);
res("GET", `${A}/conversation`, { agentId: "agent-1", threadId: "th1", activeTurnId: null, revision: 5, messages: [message], readState });
res("GET", `${A}/conversation-page`, { agentId: "agent-1", threadId: null, activeTurnId: "t1", revision: 5, messages: [message], references: { msg0: message }, pageInfo: { hasOlder: false, olderCursor: null }, readState });
res("POST", `${A}/conversation/read`, readState);
res("GET", "/v1/messages/search", { results: [{ agentId: "agent-1", message }], total: 1, nextCursor: null });
res("POST", `${A}/messages`, { messageId: "msg1", deliveries: [{ id: "d1", recipientAgentId: "agent-1", status: "queued", position: 1 }] });
res("GET", `${A}/queue`, { agentId: "agent-1", deliveries: [queueDelivery, { ...queueDelivery, sender: { kind: "agent", agentId: "agent-2" } }, { ...queueDelivery, sender: { kind: "user" } }] });
res("GET", `${A}/skills`, [{ id: "s1", agentId: "agent-1", extra: { botId: "x" } }]);
res("GET", "/v1/me", { error: "denied", code: "session_expired" }, 401);
res("GET", "/v1/me", { error: "update", code: "host_update_required", host: { appVersion: "2", protocol: { minimum: 1, maximum: 3 }, capabilities: ["agents"] }, client: { appVersion: "1", protocol: 1 } }, 426);

// ---- provider-aware profiles (v4 to v8 base codecs): other providers, models, efforts, auth kinds
for (const provider of ["opencode", "antigravity", "cursor", "pi", "muse", "kimi-k2", "Bad_Id"]) {
  res("GET", "/v1/agents", [{ ...bot, provider, model: "a[b]c,d=e" }]);
  res("GET", "/v1/agents/status", { phase: "ready", cliVersion: null, auth: { kind: provider, email: null }, providers: [{ id: provider, state: "error", version: null, message: "m", displayName: "Kimi" }], capabilities: { chat: "ready", browser: "ready", computerUse: "ready" }, message: null, fullAccess: true });
  res("GET", "/v1/agents/models", [{ provider, id: "m", name: "M", description: "d", defaultReasoningEffort: "ultra", supportedReasoningEfforts: ["none", "minimal", "low"] }]);
  req("PATCH", A, { provider, model: "x[y]", reasoningEffort: "none" });
}
res("GET", "/v1/compatibility", { appVersion: "1", protocol: { minimum: 1, maximum: 8 }, capabilities: Array.from({ length: 100 }, (_, i) => `capability-${i}`) });
res("GET", "/v1/compatibility", { appVersion: "1", protocol: { minimum: 1, maximum: 8 }, capabilities: Array.from({ length: 65 }, (_, i) => `capability-${i}`) });

// ---- v2 (WebRTC) bodyless and remote viewer routes
req("GET", "/v1/me", {});
req("GET", "/v1/agents/agent-1/queue", {});
req("DELETE", "/v1/agents/agent-1", {});
req("DELETE", "/v1/agents/agent-1/memories/mem1", {});
req("POST", "/v1/agents/agent-1/routines/r1/test", {});
req("GET", "/v1/remote-screen/sessions/abc-1/viewer", {});
req("POST", "/v1/remote-screen/sessions/abc-1/moonlight/x/y", { any: [1, 2] });
res("GET", "/v1/remote-screen/sessions/abc-1/viewer", { html: "<p>", n: 1 });
res("POST", "/v1/remote-screen/sessions/abc-1/authorize", null);
res("DELETE", "/v1/agents/agent-1", {}, 204);
res("GET", "/v1/me", member, 204);
