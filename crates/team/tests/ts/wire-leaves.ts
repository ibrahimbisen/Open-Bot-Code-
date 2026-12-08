// Hand-written descriptions of the leaf checks that the TypeScript codecs build as closures
// (`(value) => { if (...) throw ... }`). Key: "<route> <REQ|RES><path>", the first place a function is used;
// the same function object elsewhere gets the same description. The conformance run replays thousands of
// generated inputs against the real TypeScript decoder, so a wrong description fails the Rust test.
const hexColor = (message: string) => ({ op: "regex", pattern: "^#[0-9a-f]{6}$", message });
const int = (min: number, max: number, message: string) => ({ op: "int", min, max, message });
const colorRequest = (message: string, color: object) => ({
  op: "exactKeys",
  names: ["agentId", "color"],
  message,
  inner: { op: "fields", required: { agentId: { op: "identifier" }, color: { op: "nullable", inner: color } }, optional: {} },
});

export const LEAVES: Record<string, object> = {
  "/v1/admin/host/voice-model RES.models[].progress[]": { op: "num", min: 0, max: 100, message: "Invalid admin progress." },
  "/v1/admin/host/signal-home RES.preferred[]": { op: "regex", pattern: "^[a-z0-9-]{1,32}$", message: "Invalid admin identifier." },
  "/v1/admin/host/turn-limits RES.turnLimit[]": { op: "literalOr", literal: "unlimited", inner: int(1, 128, "Invalid turn limit.") },
  "/v1/admin/host/turn-limits RES.automaticTurnLimit[]": int(1, 1024, "Invalid turn limit."),
  "/v1/admin/host/turn-limits RES.agentTaskLimit[]": int(1, 64, "Invalid turn limit."),
  "/v1/admin/host/turn-limits RES.defaultAgentTaskLimit": int(1, 64, "Invalid turn limit."),
  "/v1/admin/host/appearance REQ.appearance[].color[]": hexColor("Invalid admin colour."),
  "/v1/usage-credits/list RES.accounts[].accountId": { op: "regex", pattern: "^(?:default|a[0-9a-f]{16})$", message: "Invalid provider account." },
  "/v1/agent-colors RES.agents[].color": hexColor("Invalid agent color."),
  "/v1/agent-colors/set REQ": colorRequest("Invalid agent color request.", hexColor("Invalid agent color.")),
  "/v1/chat-colors RES.agents[].color": hexColor("Invalid chat color."),
  "/v1/chat-colors/set REQ": colorRequest("Invalid chat color request.", hexColor("Invalid chat color.")),
};
