import { readFileSync } from "node:fs";
import { type Conversation, call, normalizeReply, sendAndWait, waitForReply } from "../harness/codebot";
import { executableName, rustSidecars } from "../harness/processes";
import { type Json, type Scenario, type ScenarioContext, Skipped, until } from "../harness/scenario";

const CLAUDE_MODEL = "claude-haiku-5-5";
const CLAUDE_REPLY = "E2E claude reply:";
const CUSTOM_AGENT_ID = "e2e-kimi";
const ACP_MODEL = "e2e-model";

interface AgentSummary {
  id: string;
  name: string;
  provider?: string;
  model?: string;
}

interface ClaudeEntry {
  pid: number;
  at: number;
  launch?: boolean;
  persistent?: boolean;
  structured?: boolean;
  ppid?: number;
  session?: string;
  resumed?: boolean;
  savedEntries?: number;
  model?: string;
  args?: string[];
  hasMcpConfig?: boolean;
  turn?: number;
  turnEnded?: number;
  withTool?: boolean;
  prompt?: string;
  control?: string | null;
  command?: string;
}

interface AcpEntry {
  pid: number;
  at: number;
  label: string;
  launch?: boolean;
  ppid?: number;
  client?: string | null;
  args?: string[];
  method?: string;
  sessionId?: string | null;
  modelId?: string | null;
  mcpServers?: number | null;
  prompted?: string;
  n?: number;
  mcpAtPrompt?: number | null;
  notification?: string;
  command?: string;
}

type AcpKind = "custom" | "kimi";

interface ModelOption {
  provider: string;
  id: string;
}

async function customAgentModel(context: ScenarioContext): Promise<{ model: string; listed: string[] }> {
  const options = await until(
    "the custom agent's models are listed",
    () => call<ModelOption[]>(context.page, "agent.listModels"),
    (list) => list.some((option) => option.provider === "acp" && option.id.startsWith(`${CUSTOM_AGENT_ID}/`)),
    30_000,
    500,
  );
  const listed = options
    .filter((option) => option.provider === "acp")
    .map((option) => option.id)
    .sort();
  return { model: listed.find((model) => model.startsWith(`${CUSTOM_AGENT_ID}/`)) ?? "", listed };
}

function readLog<T>(path: string): T[] {
  let text = "";
  try {
    text = readFileSync(path, "utf8");
  } catch {
    return [];
  }
  return text
    .split("\n")
    .filter((line) => line.trim().length > 0)
    .map((line) => JSON.parse(line));
}

function counts(values: Array<string | null | undefined>): Record<string, number> {
  const found: Record<string, number> = {};
  for (const value of values) {
    if (!value) continue;
    found[value] = (found[value] ?? 0) + 1;
  }
  return found;
}

function messageSummary(snapshot: Conversation): Json[] {
  return snapshot.messages.map((message) => ({
    author: message.author,
    status: message.status,
    text: message.text.slice(0, 80),
  }));
}

function parentNames(context: ScenarioContext, ppids: Array<number | undefined>): string[] {
  const rows = context.app.tree();
  const names = ppids.map((ppid) => {
    if (ppid === undefined) return "unknown";
    if (ppid === context.app.pid) return "app";
    const row = rows.find((entry) => entry.pid === ppid);
    return row ? executableName(row.command) : "gone";
  });
  return [...new Set(names)].sort();
}

function markFirstPhase(context: ScenarioContext): void {
  context.state.set("providersFirstDone", String(Date.now()));
}

const claude: Scenario = {
  id: "claude",
  phase: "first",
  title: "Claude agent on the fake Claude Code CLI: create, first reply, a turn with a tool step",
  async run(context) {
    const created = await call<AgentSummary>(context.page, "agent.createAgent", {
      name: "E2E Claude",
      description: "A Claude agent made by the end-to-end harness.",
      avatarSeed: "e2e-claude",
      avatarHue: null,
      initialMessage: "Hello Claude from the end-to-end harness.",
      provider: "claude",
      model: CLAUDE_MODEL,
    });
    context.state.set("claudeAgentId", created.id);
    const first = await waitForReply(context.page, created.id, new Set(), CLAUDE_REPLY, Date.now(), 90_000);
    const second = await sendAndWait(
      context.page,
      created.id,
      "Run one tool for the harness. [claude tool]",
      CLAUDE_REPLY,
      90_000,
    );
    markFirstPhase(context);
    const entries = readLog<ClaudeEntry>(context.providers.claudeLog);
    const turns = entries.filter((entry) => entry.turn !== undefined && entry.persistent === true);
    const sessions = [...new Set(turns.map((entry) => entry.session ?? ""))];
    if (sessions.length === 1 && sessions[0]) context.state.set("claudeSession", sessions[0]);
    const launches = entries.filter((entry) => entry.launch === true);
    const agentLaunches = launches.filter((entry) => entry.persistent === true);
    return {
      outcome: {
        created: created.id.length > 0,
        provider: created.provider ?? null,
        model: created.model ?? null,
        firstReply: first.reply.status,
        firstText: normalizeReply(first.reply.text),
        toolTurnReply: second.reply.status,
        toolTurnText: normalizeReply(second.reply.text),
        cliTurns: turns.length,
        turnsInOneSession: sessions.length === 1,
        toolStepRun: entries.some((entry) => entry.turnEnded !== undefined && entry.withTool === true),
      },
      evidence: {
        agentId: created.id,
        firstReplyMs: first.ms,
        toolTurnMs: second.ms,
        sessions,
        agentLaunches: agentLaunches.map((entry) => ({
          pid: entry.pid,
          session: entry.session ?? null,
          resumed: entry.resumed ?? false,
          model: entry.model ?? null,
          mcpConfig: entry.hasMcpConfig ?? false,
          args: entry.args ?? [],
        })),
        oneShotLaunches: launches.length - agentLaunches.length,
        structuredTurns: entries.filter((entry) => entry.turn !== undefined && entry.structured === true).length,
        finishChecks: entries.filter(
          (entry) => entry.turn !== undefined && (entry.prompt ?? "").startsWith("CodeBot finish check"),
        ).length,
        controls: counts(entries.map((entry) => entry.control)),
        commands: counts(entries.map((entry) => entry.command)),
        messages: messageSummary(second.snapshot),
        claudeHost: rustSidecars(context.app.tree()).includes("claude-host"),
        cliParents: parentNames(
          context,
          launches.map((entry) => entry.ppid),
        ),
      },
    };
  },
};

function acpScenario(kind: AcpKind): Scenario {
  const marker = `E2E ${kind} reply:`;
  return {
    id: kind === "custom" ? "acp" : "kimi",
    phase: "first",
    title:
      kind === "custom"
        ? "Custom ACP agent (a kimi-like fake agent): save, create, first reply, second turn"
        : "Kimi agent on a fake Kimi Code CLI (ACP): create, first reply, second turn",
    async run(context) {
      let saved: Json = null;
      let custom: { model: string; listed: string[] } | null = null;
      if (kind === "custom") {
        saved = await call<Json>(context.page, "customAgents.save", {
          id: CUSTOM_AGENT_ID,
          name: "E2E Kimi",
          command: context.providers.customAcp,
          args: ["acp"],
          env: [{ name: "E2E_CUSTOM_AGENT", value: "1" }],
          usagePrompt: null,
        });
        custom = await customAgentModel(context);
      }
      const created = await call<AgentSummary>(context.page, "agent.createAgent", {
        name: kind === "custom" ? "E2E Custom ACP" : "E2E Kimi",
        description: "An ACP agent made by the end-to-end harness.",
        avatarSeed: `e2e-${kind}`,
        avatarHue: null,
        initialMessage: `Hello ${kind} agent from the end-to-end harness.`,
        provider: kind === "custom" ? "acp" : "kimi",
        model: custom ? custom.model : ACP_MODEL,
      });
      context.state.set(`${kind}AgentId`, created.id);
      const first = await waitForReply(context.page, created.id, new Set(), marker, Date.now(), 90_000);
      const second = await sendAndWait(
        context.page,
        created.id,
        `Second ${kind} turn from the harness.`,
        marker,
        90_000,
      );
      markFirstPhase(context);
      const entries = readLog<AcpEntry>(context.providers.acpLog).filter((entry) => entry.label === kind);
      const prompts = entries.filter((entry) => entry.prompted !== undefined);
      const sessions = [...new Set(prompts.map((entry) => entry.prompted ?? ""))];
      if (sessions.length === 1 && sessions[0]) context.state.set(`${kind}Session`, sessions[0]);
      const customAgents = kind === "custom" ? await call<Json[]>(context.page, "customAgents.list") : [];
      return {
        outcome: {
          ...(custom ? { saved: saved !== null, listed: customAgents.length, models: custom.listed.join(",") } : {}),
          created: created.id.length > 0,
          provider: created.provider ?? null,
          model: created.model ?? null,
          firstReply: first.reply.status,
          firstText: normalizeReply(first.reply.text),
          secondReply: second.reply.status,
          secondText: normalizeReply(second.reply.text),
          initialized: entries.some((entry) => entry.method === "initialize"),
          prompts: prompts.length,
          promptsInOneSession: sessions.length === 1,
          toolsAtEveryPrompt: prompts.every((entry) => (entry.mcpAtPrompt ?? 0) > 0),
        },
        evidence: {
          agentId: created.id,
          firstReplyMs: first.ms,
          secondTurnMs: second.ms,
          sessions,
          processes: [...new Set(entries.map((entry) => entry.pid))].length,
          launches: entries.filter((entry) => entry.launch === true).map((entry) => entry.args ?? []),
          methods: counts(entries.map((entry) => entry.method ?? entry.notification)),
          commands: counts(entries.map((entry) => entry.command)),
          messages: messageSummary(second.snapshot),
          providerHost: rustSidecars(context.app.tree()).includes("provider-host"),
          agentParents: parentNames(
            context,
            entries.filter((entry) => entry.launch === true).map((entry) => entry.ppid),
          ),
          initializeParams: [...new Set(entries.map((entry) => entry.client ?? "").filter(Boolean))],
        },
      };
    },
  };
}

const RESTART_TEXT = "Hello again after the restart.";
const RESTART_TEXT_2 = "One more message after the restart.";

const providersRestart: Scenario = {
  id: "providers-restart",
  phase: "restart",
  title: "After a relaunch, the Claude, custom ACP and Kimi agents answer again and resume their sessions",
  async run(context) {
    const since = Number(context.state.get("providersFirstDone") ?? "0");
    const kinds = [
      { key: "claude", marker: CLAUDE_REPLY },
      { key: "custom", marker: "E2E custom reply:" },
      { key: "kimi", marker: "E2E kimi reply:" },
    ];
    const known = kinds.filter((kind) => context.state.has(`${kind.key}AgentId`));
    if (known.length === 0) throw new Skipped("No Claude or ACP agent: those scenarios did not run or pass.");
    const outcome: Record<string, string | number | boolean | null> = {};
    const evidence: Record<string, Json> = {};
    for (const kind of kinds) {
      const id = context.state.get(`${kind.key}AgentId`);
      if (!id) {
        outcome[`${kind.key}Reply`] = null;
        continue;
      }
      try {
        const { reply, ms } = await sendAndWait(context.page, id, RESTART_TEXT, kind.marker, 90_000);
        outcome[`${kind.key}Reply`] = reply.status;
        outcome[`${kind.key}Text`] = normalizeReply(reply.text);
        evidence[`${kind.key}Ms`] = ms;
        if (kind.key !== "claude") {
          const again = await sendAndWait(context.page, id, RESTART_TEXT_2, kind.marker, 90_000);
          outcome[`${kind.key}SecondReply`] = again.reply.status;
          outcome[`${kind.key}SecondText`] = normalizeReply(again.reply.text);
        }
      } catch (error) {
        outcome[`${kind.key}Reply`] = "none";
        evidence[`${kind.key}Error`] = error instanceof Error ? error.message.slice(0, 400) : String(error);
      }
    }
    const claudeEntries = readLog<ClaudeEntry>(context.providers.claudeLog).filter((entry) => entry.at > since);
    const claudeSession = context.state.get("claudeSession") ?? null;
    if (context.state.has("claudeAgentId")) {
      const turns = claudeEntries.filter((entry) => entry.turn !== undefined && entry.persistent === true);
      outcome.claudeSameSession = claudeSession !== null && turns.some((entry) => entry.session === claudeSession);
      outcome.claudeResumed = claudeEntries.some(
        (entry) =>
          entry.launch === true &&
          entry.persistent === true &&
          entry.resumed === true &&
          entry.session === claudeSession,
      );
      evidence.claudeLaunches = claudeEntries
        .filter((entry) => entry.launch === true)
        .map((entry) => ({
          session: entry.session ?? null,
          resumed: entry.resumed ?? false,
          saved: entry.savedEntries ?? 0,
        }));
    }
    const acpEntries = readLog<AcpEntry>(context.providers.acpLog).filter((entry) => entry.at > since);
    for (const kind of ["custom", "kimi"] as const) {
      if (!context.state.has(`${kind}AgentId`)) continue;
      const session = context.state.get(`${kind}Session`) ?? null;
      const mine = acpEntries.filter((entry) => entry.label === kind);
      outcome[`${kind}SameSession`] =
        session !== null && mine.some((entry) => entry.prompted !== undefined && entry.prompted === session);
      outcome[`${kind}Reopened`] = mine.some(
        (entry) =>
          (entry.method === "session/load" || entry.method === "session/resume") && entry.sessionId === session,
      );
      const restartPrompts = mine.filter((entry) => entry.prompted !== undefined);
      outcome[`${kind}ToolsAtEveryPrompt`] =
        restartPrompts.length > 0 && restartPrompts.every((entry) => (entry.mcpAtPrompt ?? 0) > 0);
      evidence[`${kind}Prompts`] = restartPrompts.map((entry) => ({
        session: entry.prompted ?? null,
        mcpAtPrompt: entry.mcpAtPrompt ?? null,
      }));
      const reloads = mine.filter(
        (entry) =>
          (entry.method === "session/load" || entry.method === "session/resume") && entry.sessionId === session,
      );
      outcome[`${kind}ReloadsKeepTools`] = reloads.length > 0 && reloads.every((entry) => (entry.mcpServers ?? 0) > 0);
      evidence[`${kind}Loads`] = reloads.map((entry) => ({ pid: entry.pid, mcpServers: entry.mcpServers ?? null }));
      evidence[`${kind}Methods`] = counts(mine.map((entry) => entry.method ?? entry.notification));
    }
    evidence.sidecars = rustSidecars(context.app.tree());
    return { outcome, evidence };
  },
};

export const PROVIDER_SCENARIOS: Scenario[] = [claude, acpScenario("custom"), acpScenario("kimi")];
export const PROVIDER_RESTART_SCENARIOS: Scenario[] = [providersRestart];
