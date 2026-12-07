import type { AgentProviderId } from "@codebot/contracts/agent-providers";
import {
  canAdministerServer,
  DEFAULT_HOST_BORROW_SETTINGS,
  DEFAULT_PROVIDER_ACCOUNT_ID,
  decodeHostBorrowSettings,
  decodePersonPoolRule,
  type HostBorrowAccount,
  type HostBorrowOverview,
  type HostBorrowReason,
  type HostBorrowSettings,
  type HostBorrowStatus,
  minutesInHours,
  type PersonPool,
  type PersonPoolInput,
  type PersonPoolRule,
  type TeamMemberSummary,
} from "@codebot/contracts/ipc";
import { isDynamicRecord } from "@codebot/contracts/runtime-values";
import { sourceText } from "@codebot/i18n/source";
import { createCodeBotLogger, toLogValue } from "@codebot/logging";
import { Effect, Schema } from "effect";
import { type PersonAccountsSource, setPersonAccountsSource } from "../backend/agent/person-accounts";
import { providerForAgent } from "../backend/agent/thread-items";
import type { AgentService } from "../backend/agent-service";
import type { AgentAccessStore } from "./agent-access-store";
import { PreferenceStore } from "./preference-file";
import type { TeamStore } from "./team-store";

const logger = createCodeBotLogger("host-borrow");

class HostBorrowFailed extends Schema.TaggedError<HostBorrowFailed>()("HostBorrowFailed", {
  cause: Schema.Defect(),
}) {}

export const HOST_BORROW_PREFERENCE_FILE = "codebot-host-borrow-v1.json";
const CHECK_INTERVAL_MS = 30_000;
const SIGN_IN_CLAIM_MS = 15 * 60_000;
const STOP_PAUSE_MS = 60 * 60_000;

interface PoolSetting {
  enabled: boolean;
  rule: PersonPoolRule | null;
}

interface HostBorrowFile {
  settings: HostBorrowSettings;
  ruleChosen: boolean;
  owners: Record<string, string>;
  pools: Record<string, Record<string, PoolSetting>>;
  hostRules: Record<string, PersonPoolRule>;
}

const EMPTY_FILE: HostBorrowFile = {
  settings: DEFAULT_HOST_BORROW_SETTINGS,
  ruleChosen: false,
  owners: {},
  pools: {},
  hostRules: {},
};

function decodeOwners(value: unknown): Record<string, string> {
  if (!isDynamicRecord(value)) return {};
  const owners: Record<string, string> = {};
  for (const [accountId, memberId] of Object.entries(value))
    if (/^a[0-9a-f]{16}$/u.test(accountId) && typeof memberId === "string" && memberId.length > 0)
      owners[accountId] = memberId;
  return owners;
}

function decodeRule(value: unknown): PersonPoolRule | null {
  try {
    return decodePersonPoolRule(value ?? null);
  } catch {
    return null;
  }
}

function decodePools(value: unknown): Record<string, Record<string, PoolSetting>> {
  if (!isDynamicRecord(value)) return {};
  const pools: Record<string, Record<string, PoolSetting>> = {};
  for (const [memberId, providers] of Object.entries(value)) {
    if (!isDynamicRecord(providers)) continue;
    const own: Record<string, PoolSetting> = {};
    for (const [provider, setting] of Object.entries(providers))
      if (isDynamicRecord(setting) && typeof setting.enabled === "boolean")
        own[provider] = { enabled: setting.enabled, rule: decodeRule(setting.rule) };
    pools[memberId] = own;
  }
  return pools;
}

function decodeHostRules(value: unknown): Record<string, PersonPoolRule> {
  if (!isDynamicRecord(value)) return {};
  const rules: Record<string, PersonPoolRule> = {};
  for (const [provider, rule] of Object.entries(value)) {
    const decoded = decodeRule(rule);
    if (decoded) rules[provider] = decoded;
  }
  return rules;
}

function decodeSettings(value: unknown): HostBorrowSettings {
  try {
    return decodeHostBorrowSettings(value);
  } catch {
    return DEFAULT_HOST_BORROW_SETTINGS;
  }
}

function decodeHostBorrowFile(parsed: unknown): HostBorrowFile | null {
  if (!isDynamicRecord(parsed) || parsed.version !== 1) return null;
  return {
    settings: decodeSettings(parsed.settings),
    ruleChosen: parsed.ruleChosen === true,
    owners: decodeOwners(parsed.owners),
    pools: decodePools(parsed.pools),
    hostRules: decodeHostRules(parsed.hostRules),
  };
}

export interface HostBorrowDependencies {
  path: string;
  service: Pick<
    AgentService,
    | "listAgents"
    | "personAccountRows"
    | "updateAgent"
    | "removeProviderAccount"
    | "workingAgentIds"
    | "stopTurns"
    | "peopleChanged"
  >;
  team: Pick<TeamStore, "configured" | "getIdentity" | "getMember" | "listMembers">;
  agentAccess: Pick<AgentAccessStore, "levels">;
  idleSeconds: () => number | null;
  now?: () => Date;
}

interface BorrowState {
  borrowable: boolean;
  reason: HostBorrowReason;
}

export class HostBorrowService {
  readonly #dependencies: HostBorrowDependencies;
  readonly #store: PreferenceStore<HostBorrowFile>;
  readonly #now: () => Date;
  #pending: { provider: AgentProviderId; memberId: string; until: number } | null = null;
  #pausedUntil: number | null = null;
  #timer: ReturnType<typeof setInterval> | null = null;
  #lastBorrowable: boolean | null = null;
  readonly #claimed = new Map<string, string>();

  constructor(dependencies: HostBorrowDependencies) {
    this.#dependencies = dependencies;
    this.#now = dependencies.now ?? (() => new Date());
    this.#store = new PreferenceStore<HostBorrowFile>({
      path: dependencies.path,
      defaultValue: EMPTY_FILE,
      decode: decodeHostBorrowFile,
    });
  }

  load() {
    return this.#store.load().pipe(
      Effect.tap(() =>
        Effect.sync(() => {
          setPersonAccountsSource(this.source());
          this.#timer = setInterval(() => this.tick(), CHECK_INTERVAL_MS);
          this.#timer.unref?.();
        }),
      ),
    );
  }

  close(): void {
    if (this.#timer) clearInterval(this.#timer);
    this.#timer = null;
    setPersonAccountsSource(null);
  }

  source(): PersonAccountsSource {
    return {
      ownerOf: (accountId) => this.#ownerOf(accountId),
      pendingOwner: (provider) => {
        const pending = this.#pending;
        return pending && pending.provider === provider && pending.until > this.#now().getTime()
          ? pending.memberId
          : null;
      },
      claimNew: (provider, accountId, owner) => {
        if (this.#pending?.provider === provider && this.#pending.memberId === owner) this.#pending = null;
        this.#claimed.set(accountId, owner);
        this.#save((file) => ({ ...file, owners: { ...file.owners, [accountId]: owner } }));
      },
      personOf: (agentId) => this.personOf(agentId),
      fallback: (memberId) => this.#store.get().settings.fallback.includes(memberId),
      hasOwnAccount: (memberId, provider) =>
        this.#accountsOf(memberId).some((account) => account.provider === provider && account.state === "connected"),
      poolOn: (memberId, provider) => this.#store.get().pools[memberId]?.[provider]?.enabled === true,
      rule: (person, provider) =>
        person === null
          ? (this.#store.get().hostRules[provider] ?? null)
          : (this.#store.get().pools[person]?.[provider]?.rule ?? null),
      mayStart: (agentId) => this.personOf(agentId) === null || this.state().borrowable,
    };
  }

  personOf(agentId: string): string | null {
    const serverId = this.#dependencies.team.getIdentity()?.serverId;
    if (!serverId) return null;
    const levels = this.#dependencies.agentAccess.levels(serverId);
    if (levels === "closed") return null;
    const memberId = levels.owners?.[agentId];
    if (!memberId) return null;
    const member = this.#member(memberId);
    return member && canAdministerServer(member.role) ? null : memberId;
  }

  state(): BorrowState {
    const { settings } = this.#store.get();
    if (settings.mode === "never") return { borrowable: false, reason: "never" };
    const now = this.#now();
    if (this.#pausedUntil !== null && this.#pausedUntil > now.getTime()) return { borrowable: false, reason: "paused" };
    if (settings.hours && !minutesInHours(settings.hours, now.getHours() * 60 + now.getMinutes()))
      return { borrowable: false, reason: "outside-hours" };
    if (settings.mode === "idle") {
      const idle = this.#dependencies.idleSeconds();
      if (idle !== null && idle < settings.idleMinutes * 60) return { borrowable: false, reason: "owner-active" };
    }
    return { borrowable: true, reason: "allowed" };
  }

  borrowableFor(memberId: string): BorrowState {
    const member = this.#member(memberId);
    if (member && canAdministerServer(member.role)) return { borrowable: true, reason: "allowed" };
    return this.state();
  }

  status(member: Pick<TeamMemberSummary, "id" | "role">): HostBorrowStatus {
    const { settings, pools } = this.#store.get();
    const person = canAdministerServer(member.role) ? null : member.id;
    const state = person === null ? { borrowable: true, reason: "allowed" as const } : this.state();
    const own = person === null ? {} : (pools[person] ?? {});
    return {
      ...state,
      mode: settings.mode,
      idleMinutes: settings.idleMinutes,
      hours: settings.hours,
      fallback: person === null || settings.fallback.includes(person),
      accounts: person === null ? [] : this.#accountsOf(person),
      pools: Object.entries(own).map(
        ([provider, setting]): PersonPool => ({ provider, enabled: setting.enabled, rule: setting.rule }),
      ),
    };
  }

  beginSignIn(memberId: string, provider: AgentProviderId): void {
    this.#pending = { provider, memberId, until: this.#now().getTime() + SIGN_IN_CLAIM_MS };
  }

  endSignIn(memberId: string): void {
    if (this.#pending?.memberId === memberId) this.#pending = null;
  }

  readonly setPool = Effect.fn("HostBorrowService.setPool")(function* (
    this: HostBorrowService,
    member: Pick<TeamMemberSummary, "id" | "role">,
    input: PersonPoolInput,
  ) {
    if (canAdministerServer(member.role)) {
      yield* this.#store.update((file) => {
        const { [input.provider]: _previous, ...hostRules } = file.hostRules;
        return { ...file, hostRules: input.rule ? { ...hostRules, [input.provider]: input.rule } : hostRules };
      });
    } else {
      yield* this.#store.update((file) => ({
        ...file,
        pools: {
          ...file.pools,
          [member.id]: { ...file.pools[member.id], [input.provider]: { enabled: input.enabled, rule: input.rule } },
        },
      }));
    }
    this.#dependencies.service.peopleChanged();
    return this.status(member);
  }).bind(this);

  readonly removeAccount = Effect.fn("HostBorrowService.removeAccount")(function* (
    this: HostBorrowService,
    member: Pick<TeamMemberSummary, "id" | "role">,
    provider: AgentProviderId,
    accountId: string,
  ) {
    const owner = this.#ownerOf(accountId);
    if (!owner || (owner !== member.id && !canAdministerServer(member.role)))
      return yield* new HostBorrowFailed({ cause: new Error(sourceText("error.host.borrowAccountNotYours")) });
    yield* this.#dependencies.service.removeProviderAccount(provider, accountId);
    yield* this.#store.update((file) => {
      const { [accountId]: _removed, ...owners } = file.owners;
      return { ...file, owners };
    });
    this.#claimed.delete(accountId);
    return this.status(member);
  }).bind(this);

  overview(): HostBorrowOverview {
    const { settings, ruleChosen } = this.#store.get();
    const working = new Set(this.#dependencies.service.workingAgentIds());
    const agents = this.#dependencies.service.listAgents();
    const people = new Map<string, string[]>();
    for (const agent of agents) {
      const person = this.personOf(agent.id);
      if (person === null) continue;
      const running = people.get(person) ?? [];
      if (working.has(agent.id)) running.push(agent.id);
      people.set(person, running);
    }
    for (const row of this.#dependencies.service.personAccountRows()) {
      const memberId = this.#ownerOf(row.id);
      if (memberId && !people.has(memberId)) people.set(memberId, []);
    }
    for (const member of this.#members())
      if (member.role === "member" && !people.has(member.id)) people.set(member.id, []);
    const idle = this.#dependencies.idleSeconds();
    const pausedUntil =
      this.#pausedUntil !== null && this.#pausedUntil > this.#now().getTime() ? this.#pausedUntil : null;
    return {
      settings,
      ruleChosen,
      ...this.state(),
      idleSeconds: idle === null ? null : Math.max(0, Math.floor(idle)),
      pausedUntil,
      members: [...people].map(([memberId, runningAgentIds]) => {
        const member = this.#member(memberId);
        return {
          memberId,
          name: (member?.name || member?.username || memberId).slice(0, 200),
          fallback: settings.fallback.includes(memberId),
          accounts: this.#accountsOf(memberId),
          runningAgentIds,
        };
      }),
    };
  }

  readonly setSettings = Effect.fn("HostBorrowService.setSettings")(function* (
    this: HostBorrowService,
    settings: HostBorrowSettings,
  ) {
    const previous = this.#store.get().settings.mode;
    yield* this.#store.update((file) => ({ ...file, settings, ruleChosen: true }));
    if (settings.mode !== previous) this.#pausedUntil = null;
    this.tick();
    return this.overview();
  }).bind(this);

  readonly stopAll = Effect.fn("HostBorrowService.stopAll")(function* (this: HostBorrowService) {
    this.#pausedUntil = this.#now().getTime() + STOP_PAUSE_MS;
    const borrowed = new Set(
      this.#dependencies.service
        .listAgents()
        .filter((agent) => this.personOf(agent.id) !== null)
        .map((agent) => agent.id),
    );
    const stopped = yield* this.#dependencies.service.stopTurns(borrowed);
    logger.info("The owner stopped the work of members on this computer.", { stopped });
    this.tick();
    return { stopped };
  }).bind(this);

  isBorrowableFor(memberId: string): boolean {
    return this.borrowableFor(memberId).borrowable;
  }

  tick(): void {
    const borrowable = this.state().borrowable;
    if (borrowable !== this.#lastBorrowable) {
      this.#lastBorrowable = borrowable;
      this.#dependencies.service.peopleChanged();
    }
    this.reconcile();
  }

  reconcile(): void {
    const rows = this.#dependencies.service.personAccountRows();
    for (const agent of this.#dependencies.service.listAgents()) {
      const person = this.personOf(agent.id);
      if (person === null) continue;
      const provider = providerForAgent(agent);
      const current = agent.providerAccountId ?? DEFAULT_PROVIDER_ACCOUNT_ID;
      if (this.#ownerOf(current) === person) continue;
      const own = rows.find(
        (row) => row.provider === provider && row.state === "connected" && this.#ownerOf(row.id) === person,
      );
      if (!own) continue;
      Effect.runFork(
        this.#dependencies.service
          .updateAgent({ agentId: agent.id, providerAccountId: own.id }, undefined, false)
          .pipe(
            Effect.catch((error) =>
              Effect.sync(() => logger.warn("A member agent did not move to its own account.", toLogValue(error))),
            ),
          ),
      );
    }
  }

  #members(): TeamMemberSummary[] {
    return this.#dependencies.team.configured ? this.#dependencies.team.listMembers() : [];
  }

  #member(memberId: string): TeamMemberSummary | null {
    return (
      this.#dependencies.team.getMember(memberId) ?? this.#members().find((member) => member.id === memberId) ?? null
    );
  }

  #ownerOf(accountId: string): string | null {
    return this.#claimed.get(accountId) ?? this.#store.get().owners[accountId] ?? null;
  }

  #accountsOf(memberId: string): HostBorrowAccount[] {
    return this.#dependencies.service
      .personAccountRows()
      .filter((row) => this.#ownerOf(row.id) === memberId)
      .map((row) => ({ provider: row.provider, accountId: row.id, label: row.label, state: row.state }));
  }

  #save(change: (file: HostBorrowFile) => HostBorrowFile): void {
    Effect.runFork(
      this.#store
        .update(change)
        .pipe(
          Effect.catch((error) =>
            Effect.sync(() => logger.warn("The sharing settings did not save.", toLogValue(error))),
          ),
        ),
    );
  }
}
