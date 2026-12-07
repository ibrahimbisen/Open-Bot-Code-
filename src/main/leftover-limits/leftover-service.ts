import { randomUUID } from "node:crypto";
import {
  type AccountUsage,
  type AddLeftoverJobInput,
  type AgentEvent,
  type AgentProviderId,
  type AgentSummary,
  agentNextProviderAccountId,
  DEFAULT_PROVIDER_ACCOUNT_ID,
  LEFTOVER_LIMITS,
  LEFTOVER_REMINDER_JOB_TEXT_LIMIT,
  type LeftoverAccount,
  type LeftoverJob,
  type LeftoverOverview,
  type LeftoverPerson,
  type LeftoverSettings,
  type LeftoverStartedJob,
} from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import { createCodeBotLogger, toLogValue } from "@codebot/logging";
import { Effect, Schema, Semaphore } from "effect";
import {
  aboveFloor,
  accountKey,
  type LeftoverAccountRef,
  limitAccount,
  limitWindows,
  matchesRule,
  newResetWindow,
  ruleWindow,
  sameAccount,
} from "./leftover-model";
import type { LeftoverPersonRecord, LeftoverStore } from "./leftover-store";

const logger = createCodeBotLogger("leftover-limits");

export class LeftoverFailed extends Schema.TaggedError<LeftoverFailed>()("LeftoverFailed", {
  cause: Schema.Defect(),
}) {}

export class LeftoverRefusal extends Error {}

function refused(text: string): LeftoverFailed {
  return new LeftoverFailed({ cause: new LeftoverRefusal(text) });
}

export type LeftoverReminderEvent = Extract<AgentEvent, { type: "leftover-reminder" }>;

export interface LeftoverPersonInfo {
  key: string;
  name: string;
  owner: boolean;
}

export interface LeftoverViewer {
  key: string;
  owner: boolean;
}

export type LeftoverAgent = Pick<
  AgentSummary,
  "id" | "provider" | "providerAccountId" | "pendingRuntime" | "backupModels"
>;

export interface LeftoverJobStart {
  personKey: string;
  agentId: string;
  prompt: string;
  account: LeftoverAccountRef;
}

export interface LeftoverServiceDependencies {
  people(): readonly LeftoverPersonInfo[];
  accountsOf(person: LeftoverPersonInfo, known: readonly LeftoverAccountRef[]): readonly LeftoverAccountRef[];
  usage(): Effect.Effect<AccountUsage, unknown>;
  knownUsage(): AccountUsage;
  accountLabel(account: LeftoverAccountRef): string | null;
  agents(): readonly LeftoverAgent[];
  agentAllowed(personKey: string, agentId: string): boolean;
  poolAccounts(provider: AgentProviderId, person: LeftoverPersonInfo): readonly string[] | null;
  startJob(start: LeftoverJobStart): Effect.Effect<{ taskId: string | null }, unknown>;
  jobRunning(job: LeftoverStartedJob): boolean;
  notify(personKey: string, event: LeftoverReminderEvent): void;
  now?: () => number;
}

interface PersonAccounts {
  person: LeftoverPersonInfo;
  record: LeftoverPersonRecord;
  accounts: LeftoverAccount[];
}

export class LeftoverService {
  readonly #store: LeftoverStore;
  readonly #dependencies: LeftoverServiceDependencies;
  readonly #ticks = Semaphore.makeUnsafe(1);

  constructor(store: LeftoverStore, dependencies: LeftoverServiceDependencies) {
    this.#store = store;
    this.#dependencies = dependencies;
  }

  #nowSeconds(): number {
    return (this.#dependencies.now?.() ?? Date.now()) / 1000;
  }

  #person(key: string): LeftoverPersonInfo | null {
    return this.#dependencies.people().find((person) => person.key === key) ?? null;
  }

  #accounts(usage: AccountUsage, person: LeftoverPersonInfo, record: LeftoverPersonRecord): LeftoverAccount[] {
    const now = this.#nowSeconds();
    const rows = new Map<string, LeftoverAccount>();
    const known: LeftoverAccountRef[] = [];
    for (const limit of usage.limits) {
      const account = limitAccount(limit);
      if (!account || rows.has(accountKey(account))) continue;
      const windows = limitWindows(limit, now);
      if (!windows.fiveHour && !windows.weekly) continue;
      known.push(account);
      rows.set(accountKey(account), {
        ...account,
        label: this.#dependencies.accountLabel(account),
        ...windows,
        matchesRule: false,
      });
    }
    const own = this.#dependencies.accountsOf(person, known);
    return own.flatMap((account) => {
      const row = rows.get(accountKey(account));
      return row ? [{ ...row, matchesRule: matchesRule(row, record.settings, now) }] : [];
    });
  }

  #everyone(usage: AccountUsage): PersonAccounts[] {
    return this.#dependencies
      .people()
      .slice(0, LEFTOVER_LIMITS.people)
      .map((person) => {
        const record = this.#store.get(person.key);
        return { person, record, accounts: this.#accounts(usage, person, record) };
      });
  }

  #view(viewer: LeftoverViewer, usage: AccountUsage): LeftoverOverview {
    const people: LeftoverPerson[] = this.#everyone(usage).flatMap(({ person, record, accounts }) => {
      const self = person.key === viewer.key;
      if (!self && !viewer.owner) return [];
      const hidden = !self && record.settings.hidden;
      return [
        {
          personId: person.key,
          name: person.name.slice(0, LEFTOVER_LIMITS.name),
          self,
          hidden,
          accounts: hidden ? [] : accounts.slice(0, LEFTOVER_LIMITS.accounts),
        },
      ];
    });
    const own = this.#store.get(viewer.key);
    return {
      people: people.sort((left, right) => Number(right.self) - Number(left.self)),
      settings: own.settings,
      jobs: own.jobs,
      started: own.started,
    };
  }

  #usage(): Effect.Effect<AccountUsage> {
    return this.#dependencies.usage().pipe(
      Effect.catch((error) =>
        Effect.sync(() => {
          logger.warn("Leftover limits could not read usage.", toLogValue(error));
          return { limits: [] };
        }),
      ),
    );
  }

  readonly overview = Effect.fn("LeftoverService.overview")(function* (this: LeftoverService, viewer: LeftoverViewer) {
    return this.#view(viewer, yield* this.#usage());
  }).bind(this);

  readonly saveSettings = Effect.fn("LeftoverService.saveSettings")(function* (
    this: LeftoverService,
    viewer: LeftoverViewer,
    settings: LeftoverSettings,
  ) {
    yield* this.#store
      .update(viewer.key, (record) => ({ record: { ...record, settings }, result: undefined }))
      .pipe(Effect.mapError((error) => new LeftoverFailed({ cause: error.cause })));
    yield* this.tick();
    return yield* this.overview(viewer);
  }).bind(this);

  readonly addJob = Effect.fn("LeftoverService.addJob")(function* (
    this: LeftoverService,
    viewer: LeftoverViewer,
    input: AddLeftoverJobInput,
  ) {
    yield* this.#requireAgent(viewer.key, input.agentId);
    if (this.#store.get(viewer.key).jobs.length >= LEFTOVER_LIMITS.jobs)
      return yield* refused(sourceText("error.team.leftoverTooManyJobs", { limit: LEFTOVER_LIMITS.jobs }));
    const job: LeftoverJob = {
      id: randomUUID(),
      prompt: input.prompt,
      agentId: input.agentId,
      state: "waiting",
      createdAt: new Date(this.#nowSeconds() * 1000).toISOString(),
    };
    yield* this.#store
      .update(viewer.key, (record) => ({ record: { ...record, jobs: [...record.jobs, job] }, result: undefined }))
      .pipe(Effect.mapError((error) => new LeftoverFailed({ cause: error.cause })));
    yield* this.tick();
    return yield* this.overview(viewer);
  }).bind(this);

  readonly removeJob = Effect.fn("LeftoverService.removeJob")(function* (
    this: LeftoverService,
    viewer: LeftoverViewer,
    jobId: string,
  ) {
    yield* this.#store
      .update(viewer.key, (record) => ({
        record: { ...record, jobs: record.jobs.filter((job) => job.id !== jobId) },
        result: undefined,
      }))
      .pipe(Effect.mapError((error) => new LeftoverFailed({ cause: error.cause })));
    return yield* this.overview(viewer);
  }).bind(this);

  readonly startJob = Effect.fn("LeftoverService.startJob")(function* (
    this: LeftoverService,
    viewer: LeftoverViewer,
    jobId: string,
  ) {
    const person = this.#person(viewer.key);
    const job = this.#store.get(viewer.key).jobs.find((candidate) => candidate.id === jobId);
    if (!person || !job) return yield* refused(sourceText("error.team.leftoverJobNotFound"));
    const usage = yield* this.#usage();
    const record = this.#store.get(person.key);
    const accounts = this.#accounts(usage, person, record);
    const account = this.#jobAccount(person.key, job.agentId, accounts);
    if (!account) return yield* refused(sourceText("error.team.leftoverNotOwnAccount"));
    if (!aboveFloor(account, record.settings))
      return yield* refused(sourceText("error.team.leftoverBelowFloor", { floor: record.settings.floorPercent }));
    yield* this.#start(person, job, account);
    return yield* this.overview(viewer);
  }).bind(this);

  readonly tick = Effect.fn("LeftoverService.tick")(function* (this: LeftoverService) {
    yield* this.#ticks.withPermit(
      Effect.gen({ self: this }, function* () {
        const usage = this.#dependencies.knownUsage();
        for (const entry of this.#everyone(usage)) yield* this.#tickPerson(entry);
      }),
    );
  }).bind(this);

  ownAccount(personKey: string, agentId: string): LeftoverAccountRef | null {
    const person = this.#person(personKey);
    const agent = this.#dependencies.agents().find((candidate) => candidate.id === agentId);
    if (!person || !agent || !this.#dependencies.agentAllowed(personKey, agent.id)) return null;
    const used = agentAccounts(agent);
    const pools = [...new Set(used.map((account) => account.provider))].flatMap((provider) =>
      (this.#dependencies.poolAccounts(provider, person) ?? []).map((accountId) => ({ provider, accountId })),
    );
    const own = this.#dependencies.accountsOf(person, [...used, ...pools]);
    const owned = (account: LeftoverAccountRef) => own.some((candidate) => sameAccount(candidate, account));
    return used.every(owned) && pools.every(owned) ? (used[0] ?? null) : null;
  }

  #jobAccount(personKey: string, agentId: string, accounts: readonly LeftoverAccount[]): LeftoverAccount | null {
    const account = this.ownAccount(personKey, agentId);
    return account ? (accounts.find((candidate) => sameAccount(candidate, account)) ?? null) : null;
  }

  #requireAgent(personKey: string, agentId: string): Effect.Effect<void, LeftoverFailed> {
    return Effect.suspend(() => {
      if (!this.#dependencies.agents().some((agent) => agent.id === agentId))
        return Effect.fail(refused(sourceText("error.team.leftoverAgentNotFound")));
      if (!this.#dependencies.agentAllowed(personKey, agentId))
        return Effect.fail(refused(sourceText("error.team.leftoverNoAccess")));
      if (!this.ownAccount(personKey, agentId))
        return Effect.fail(refused(sourceText("error.team.leftoverNotOwnAccount")));
      return Effect.void;
    });
  }

  #tickPerson({ person, record, accounts }: PersonAccounts) {
    return Effect.gen({ self: this }, function* () {
      for (const account of accounts) {
        if (!account.matchesRule) continue;
        const window = ruleWindow(account);
        const resetsAt = window?.resetsAt ?? null;
        if (resetsAt === null) continue;
        const key = accountKey(account);
        if (newResetWindow(this.#store.get(person.key).reminded[key], resetsAt)) {
          yield* this.#store
            .update(person.key, (current) => ({
              record: { ...current, reminded: { ...current.reminded, [key]: resetsAt } },
              result: undefined,
            }))
            .pipe(
              Effect.catch((error) =>
                Effect.sync(() => logger.warn("Leftover reminder not saved.", toLogValue(error))),
              ),
            );
          this.#notify(person.key, account, "reminder");
        }
        if (!aboveFloor(account, record.settings)) continue;
        const current = this.#store.get(person.key);
        if (current.started.some((started) => sameAccount(started, account) && this.#dependencies.jobRunning(started)))
          continue;
        const job = current.jobs.find((candidate) => {
          const jobAccount = this.#jobAccount(person.key, candidate.agentId, accounts);
          return jobAccount !== null && sameAccount(jobAccount, account);
        });
        if (!job) continue;
        if (record.settings.jobMode === "auto") {
          yield* this.#start(person, job, account).pipe(
            Effect.catch((error) =>
              Effect.sync(() => logger.warn("Leftover job did not start.", toLogValue(error.cause))),
            ),
          );
          continue;
        }
        if (job.state === "asking") continue;
        yield* this.#store
          .update(person.key, (latest) => ({
            record: {
              ...latest,
              jobs: latest.jobs.map((candidate) =>
                candidate.id === job.id ? { ...candidate, state: "asking" as const } : candidate,
              ),
            },
            result: undefined,
          }))
          .pipe(Effect.catch((error) => Effect.sync(() => logger.warn("Leftover job not saved.", toLogValue(error)))));
        this.#notify(person.key, account, "job-ask", job.prompt);
      }
    });
  }

  #start(person: LeftoverPersonInfo, job: LeftoverJob, account: LeftoverAccount) {
    return Effect.gen({ self: this }, function* () {
      const ref = { provider: account.provider, accountId: account.accountId };
      const { taskId } = yield* this.#dependencies
        .startJob({ personKey: person.key, agentId: job.agentId, prompt: job.prompt, account: ref })
        .pipe(Effect.mapError((cause) => new LeftoverFailed({ cause })));
      const started: LeftoverStartedJob = {
        id: job.id,
        prompt: job.prompt,
        agentId: job.agentId,
        ...ref,
        taskId,
        startedAt: new Date(this.#nowSeconds() * 1000).toISOString(),
      };
      yield* this.#store
        .update(person.key, (record) => ({
          record: {
            ...record,
            jobs: record.jobs.filter((candidate) => candidate.id !== job.id),
            started: [started, ...record.started],
          },
          result: undefined,
        }))
        .pipe(Effect.mapError((error) => new LeftoverFailed({ cause: error.cause })));
      this.#notify(person.key, account, "job-started", job.prompt);
    });
  }

  #notify(personKey: string, account: LeftoverAccount, kind: LeftoverReminderEvent["kind"], job?: string): void {
    const window = ruleWindow(account);
    this.#dependencies.notify(personKey, {
      type: "leftover-reminder",
      kind,
      provider: account.provider,
      leftPercent: window?.leftPercent ?? 0,
      resetsAt: window?.resetsAt ?? null,
      ...(job === undefined ? {} : { job: job.slice(0, LEFTOVER_REMINDER_JOB_TEXT_LIMIT) }),
    });
  }
}

function agentAccounts(agent: LeftoverAgent): LeftoverAccountRef[] {
  const choices = [
    { provider: agent.provider, accountId: agent.providerAccountId ?? DEFAULT_PROVIDER_ACCOUNT_ID },
    ...(agent.pendingRuntime
      ? [
          {
            provider: agent.pendingRuntime.provider,
            accountId: agentNextProviderAccountId(agent) ?? DEFAULT_PROVIDER_ACCOUNT_ID,
          },
        ]
      : []),
    ...(agent.backupModels?.order ?? []).map((choice) => ({
      provider: choice.provider,
      accountId: choice.providerAccountId ?? DEFAULT_PROVIDER_ACCOUNT_ID,
    })),
  ];
  return choices.filter((choice, index) => choices.findIndex((candidate) => sameAccount(candidate, choice)) === index);
}
