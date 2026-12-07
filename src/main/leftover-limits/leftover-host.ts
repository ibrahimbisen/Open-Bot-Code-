import type {
  AccountUsage,
  AccountUsageLimit,
  AgentEvent,
  AgentProviderId,
  ConversationMessageSender,
  HostProviderAccounts,
  ProviderAccountPool,
  StartAgentTaskInput,
  TeamMemberSummary,
} from "@codebot/contracts/ipc";
import { DEFAULT_PROVIDER_ACCOUNT_ID } from "@codebot/contracts/ipc";
import { createCodeBotLogger, toLogValue } from "@codebot/logging";
import { Effect } from "effect";
import { personAccounts } from "../../backend/agent/person-accounts";
import type { TeamApiLeftover } from "../team-api/dependencies";
import { memberSender } from "../team-api/request-helpers";
import type { LeftoverAccountRef } from "./leftover-model";
import {
  type LeftoverAgent,
  type LeftoverJobStart,
  type LeftoverPersonInfo,
  type LeftoverReminderEvent,
  LeftoverService,
  type LeftoverViewer,
} from "./leftover-service";
import { LeftoverStore } from "./leftover-store";

export const OWNER_LEFTOVER_KEY = "owner";
const TICK_MS = 10 * 60_000;
const RUNNING_TASK_STATES = new Set(["running", "queued"]);

const logger = createCodeBotLogger("leftover-limits");

export type LeftoverAccountsOf = (
  person: LeftoverPersonInfo,
  known: readonly LeftoverAccountRef[],
) => readonly LeftoverAccountRef[];

type AgentEventListener = (event: AgentEvent, memberId?: string) => void;

export interface LeftoverAgentsPort {
  getUsage(): Effect.Effect<AccountUsage, unknown>;
  getProviderAccountUsage(): Effect.Effect<AccountUsage, unknown>;
  listAgents(): readonly LeftoverAgent[];
  startTask(input: StartAgentTaskInput, sender?: ConversationMessageSender): Effect.Effect<{ id: string }, unknown>;
  listTasks(agentId: string): { tasks: readonly { id: string; state: string }[] };
  emit(name: "event", event: AgentEvent, memberId?: string): boolean;
  on(name: "event", listener: AgentEventListener): unknown;
  off(name: "event", listener: AgentEventListener): unknown;
}

type LeftoverJobStarter = (start: LeftoverJobStart) => Effect.Effect<{ taskId: string | null }, unknown>;

export interface LeftoverHostOptions {
  path: string;
  agents: LeftoverAgentsPort;
  providerAccounts: { list(): Omit<HostProviderAccounts, "pools">; pools(): { pools: PoolRow[] } };
  team: {
    configured: boolean;
    listMembers(): TeamMemberSummary[];
    getOwnerMemberId(): string | null;
  };
  host: () => {
    memberAgentLevel(memberId: string, agentId: string): string;
    pushLeftover(memberId: string, event: LeftoverReminderEvent): void;
  } | null;
  ownerSender: () => ConversationMessageSender | undefined;
  accountsOf?: LeftoverAccountsOf;
  personPool?: (personKey: string, provider: AgentProviderId) => readonly string[] | undefined;
  startJob?: LeftoverJobStarter;
}

type PoolRow = { provider: AgentProviderId } & ProviderAccountPool;

export const ownerHoldsHostAccounts: LeftoverAccountsOf = (person, known) => (person.owner ? known : []);

export const personHoldsOwnAccounts: LeftoverAccountsOf = (person, known) =>
  known.filter((account) => {
    const owner =
      account.accountId === DEFAULT_PROVIDER_ACCOUNT_ID ? null : personAccounts().ownerOf(account.accountId);
    return person.owner ? owner === null : owner === person.key;
  });

export function leftoverEventForLocal(event: AgentEvent, memberId: string | undefined, ownerMemberId: string | null) {
  return (
    event.type !== "leftover-reminder" ||
    memberId === undefined ||
    memberId === OWNER_LEFTOVER_KEY ||
    memberId === ownerMemberId
  );
}

export function createLeftoverHost(options: LeftoverHostOptions) {
  const { agents, providerAccounts, team } = options;
  const store = new LeftoverStore(options.path);
  const ownerId = () => (team.configured ? team.getOwnerMemberId() : null);
  const memberOf = (key: string) => (key === OWNER_LEFTOVER_KEY ? ownerId() : key);
  const people = (): LeftoverPersonInfo[] => {
    const owner = ownerId();
    const members = team.configured ? team.listMembers().filter((member) => !member.disabled) : [];
    const ownerMember = members.find((member) => member.id === owner);
    return [
      { key: OWNER_LEFTOVER_KEY, name: ownerMember ? displayName(ownerMember) : "", owner: true },
      ...members
        .filter((member) => member.id !== owner)
        .map((member) => ({ key: member.id, name: displayName(member), owner: false })),
    ];
  };
  const known = new Map<string, AccountUsageLimit>();
  const remember = (limits: readonly AccountUsageLimit[]) => {
    for (const limit of limits)
      if (!limit.readFailed && (limit.primary || limit.secondary))
        known.set(`${limit.id}:${limit.accountId ?? ""}`, limit);
  };
  const knownUsage = (): AccountUsage => ({ limits: [...known.values()] });
  const usage = (): Effect.Effect<AccountUsage, unknown> =>
    Effect.all([agents.getUsage(), agents.getProviderAccountUsage()]).pipe(
      Effect.map(([signIns, extra]) => {
        remember([
          ...signIns.limits.filter((limit) => limit.accountId === undefined),
          ...extra.limits.filter((limit) => limit.accountId !== undefined),
        ]);
        return knownUsage();
      }),
    );
  const defaultStart: LeftoverJobStarter = (start) => {
    const member = memberOf(start.personKey);
    const sender =
      start.personKey === OWNER_LEFTOVER_KEY
        ? options.ownerSender()
        : (() => {
            const found = team.listMembers().find((candidate) => candidate.id === member);
            return found ? memberSender(found) : undefined;
          })();
    return agents
      .startTask({ agentId: start.agentId, text: start.prompt }, sender)
      .pipe(Effect.map((task) => ({ taskId: task.id })));
  };
  const service = new LeftoverService(store, {
    people,
    accountsOf: options.accountsOf ?? personHoldsOwnAccounts,
    usage,
    knownUsage,
    accountLabel: (account) =>
      providerAccounts
        .list()
        .providers.find((row) => row.provider === account.provider)
        ?.accounts.find((row) => row.id === account.accountId)?.label ?? null,
    agents: () => agents.listAgents(),
    agentAllowed: (personKey, agentId) => {
      if (!agents.listAgents().some((agent) => agent.id === agentId)) return false;
      if (personKey === OWNER_LEFTOVER_KEY) return true;
      const level = options.host()?.memberAgentLevel(personKey, agentId) ?? "none";
      return level === "chat" || level === "manage";
    },
    poolAccounts: (provider, person) => {
      const own = person.owner ? undefined : options.personPool?.(person.key, provider);
      if (own !== undefined) return own;
      const pool = providerAccounts.pools().pools.find((row) => row.provider === provider);
      if (!pool) return null;
      const accounts = providerAccounts.list().providers.find((row) => row.provider === provider)?.accounts ?? [];
      return accounts.map((account) => account.id).filter((id) => !pool.leftOut.includes(id));
    },
    startJob: options.startJob ?? defaultStart,
    jobRunning: (job) => {
      if (job.taskId === null) return false;
      try {
        const task = agents.listTasks(job.agentId).tasks.find((candidate) => candidate.id === job.taskId);
        return task !== undefined && RUNNING_TASK_STATES.has(task.state);
      } catch {
        return false;
      }
    },
    notify: (personKey, event) => {
      const memberId = memberOf(personKey);
      agents.emit("event", event, memberId ?? OWNER_LEFTOVER_KEY);
      if (memberId) options.host()?.pushLeftover(memberId, event);
    },
  });
  const viewerOf = (member: TeamMemberSummary): LeftoverViewer =>
    member.id === ownerId() || member.role === "owner"
      ? { key: OWNER_LEFTOVER_KEY, owner: true }
      : { key: member.id, owner: false };
  const teamApi: TeamApiLeftover = { viewer: viewerOf, service };
  const runTick = () =>
    Effect.runFork(
      service
        .tick()
        .pipe(Effect.catch((error) => Effect.sync(() => logger.warn("Leftover check failed.", toLogValue(error))))),
    );
  return {
    store,
    service,
    teamApi,
    localViewer: (): LeftoverViewer => ({ key: OWNER_LEFTOVER_KEY, owner: true }),
    start(): () => void {
      let pending: ReturnType<typeof setTimeout> | null = null;
      const onEvent = (event: AgentEvent) => {
        if (event.type !== "usage-changed") return;
        remember(event.usage.limits);
        if (pending) return;
        pending = setTimeout(() => {
          pending = null;
          runTick();
        }, 5_000);
        pending.unref?.();
      };
      agents.on("event", onEvent);
      const interval = setInterval(runTick, TICK_MS);
      interval.unref?.();
      runTick();
      return () => {
        agents.off("event", onEvent);
        clearInterval(interval);
        if (pending) clearTimeout(pending);
      };
    },
  };
}

function displayName(member: TeamMemberSummary): string {
  return member.name?.trim() || member.username;
}

export type LeftoverHost = ReturnType<typeof createLeftoverHost>;
