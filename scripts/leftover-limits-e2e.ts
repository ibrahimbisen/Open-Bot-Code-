import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
  type AccountUsageLimit,
  type AddLeftoverJobInput,
  type AgentEvent,
  type AgentProviderId,
  type ConversationMessageSender,
  DEFAULT_LEFTOVER_SETTINGS,
  DEFAULT_PROVIDER_ACCOUNT_ID,
  type LeftoverOverview,
  type LeftoverSettings,
  type StartAgentTaskInput,
  type TeamMemberSummary,
} from "@codebot/contracts/ipc";
import {
  LEFTOVER_LIMITS_CAPABILITY,
  LEFTOVER_LIMITS_ROUTES,
} from "@codebot/contracts/team-protocol/leftover-limits-v1";
import { createFormat, translateFor } from "@codebot/i18n";
import { sourceText } from "@codebot/i18n/source";
import { notificationForLeftover } from "@codebot/team-client/agent-notifications";
import { Effect } from "effect";
import { runCauseEffect } from "../src/backend/effect-boundary";
import {
  createLeftoverHost,
  type LeftoverAccountsOf,
  type LeftoverAgentsPort,
  OWNER_LEFTOVER_KEY,
  ownerHoldsHostAccounts,
} from "../src/main/leftover-limits/leftover-host";
import { accountKey, type LeftoverAccountRef } from "../src/main/leftover-limits/leftover-model";
import type { LeftoverAgent, LeftoverReminderEvent } from "../src/main/leftover-limits/leftover-service";
import { HttpError } from "../src/main/team-api/http-error";
import type { TeamApiRequestContext } from "../src/main/team-api/request-context";
import { routeLeftoverLimits } from "../src/main/team-api/route-leftover-limits";

const ROOT = resolve(import.meta.dirname, "..");
const OUT = join(ROOT, ".codebot-build", "leftover-limits-e2e");
const STEP_DEADLINE_MS = 15_000;
const HOUR = 3600;
const OWNER_MEMBER = "member-owner";
const ADA_MEMBER = "member-ada";
const ADA_CODEX = "aada000000000001";
const OWNER_CODEX = "aee0000000000001";
const ADA_EMAIL = "ada@example.invalid";

interface Step {
  name: string;
  passed: boolean;
  detail?: unknown;
  error?: string;
}

const report: { passed: boolean; steps: Step[] } = { passed: false, steps: [] };

async function step<T>(name: string, run: () => Promise<T>): Promise<T> {
  process.stdout.write(`- ${name}\n`);
  let deadline: ReturnType<typeof setTimeout> | undefined;
  try {
    const value = await Promise.race([
      run(),
      new Promise<never>((_, reject) => {
        deadline = setTimeout(() => reject(new Error(`No result within ${STEP_DEADLINE_MS} ms.`)), STEP_DEADLINE_MS);
      }),
    ]);
    report.steps.push({ name, passed: true, detail: value });
    return value;
  } catch (error) {
    report.steps.push({ name, passed: false, error: error instanceof Error ? error.message : String(error) });
    throw error;
  } finally {
    clearTimeout(deadline);
  }
}

const nowSeconds = () => Math.floor(Date.now() / 1000);

function member(id: string, username: string, role: TeamMemberSummary["role"], email: string): TeamMemberSummary {
  return { id, username, email, name: username, role, createdAt: "2031-01-01T00:00:00.000Z", disabled: false };
}

const members = [
  member(OWNER_MEMBER, "Sam", "owner", "sam@example.invalid"),
  member(ADA_MEMBER, "Ada", "member", ADA_EMAIL),
];

function limit(
  provider: AgentProviderId,
  accountId: string | undefined,
  fiveHourUsed: number,
  weeklyUsed: number,
  weeklyResetHours: number,
): AccountUsageLimit {
  return {
    id: provider,
    ...(accountId === undefined ? {} : { accountId }),
    primary: { usedPercent: fiveHourUsed, windowDurationMins: 300, resetsAt: nowSeconds() + 2 * HOUR },
    secondary: {
      usedPercent: weeklyUsed,
      windowDurationMins: 7 * 24 * 60,
      resetsAt: nowSeconds() + weeklyResetHours * HOUR,
    },
  };
}

const usage = {
  signIns: [limit("claude", undefined, 20, 30, 30)],
  extra: [limit("codex", ADA_CODEX, 10, 40, 20), limit("codex", OWNER_CODEX, 50, 95, 100)],
};

const ownership: Record<string, string> = {
  [accountKey({ provider: "claude", accountId: DEFAULT_PROVIDER_ACCOUNT_ID })]: OWNER_LEFTOVER_KEY,
  [accountKey({ provider: "codex", accountId: OWNER_CODEX })]: OWNER_LEFTOVER_KEY,
  [accountKey({ provider: "codex", accountId: ADA_CODEX })]: ADA_MEMBER,
};

const ownLoginsPerPerson: LeftoverAccountsOf = (person, known) =>
  known.filter((account) => ownership[accountKey(account)] === person.key);

const agents: LeftoverAgent[] = [
  { id: "agent-owner", provider: "claude" },
  { id: "agent-ada", provider: "codex", providerAccountId: ADA_CODEX },
  {
    id: "agent-ada-backup",
    provider: "codex",
    providerAccountId: ADA_CODEX,
    backupModels: { automatic: true, order: [{ provider: "claude", model: "claude-sonnet-4-5" }] },
  },
  { id: "agent-owner-codex", provider: "codex", providerAccountId: OWNER_CODEX },
];

interface StartedTask {
  agentId: string;
  text: string;
  senderId: string | null;
  taskId: string;
}

let pool: { leftOut: string[] } | null = null;
const startedTasks: StartedTask[] = [];
const taskStates = new Map<string, string>();
const emitted: { event: AgentEvent; memberId: string | undefined }[] = [];
const pushes: { memberId: string; event: LeftoverReminderEvent }[] = [];
const listeners = new Set<(event: AgentEvent, memberId?: string) => void>();

const fakeAgents: LeftoverAgentsPort = {
  getUsage: () => Effect.succeed({ limits: usage.signIns }),
  getProviderAccountUsage: () => Effect.succeed({ limits: usage.extra }),
  listAgents: () => agents,
  startTask: (input: StartAgentTaskInput, sender?: ConversationMessageSender) =>
    Effect.sync(() => {
      const taskId = `task-${startedTasks.length + 1}`;
      startedTasks.push({ agentId: input.agentId, text: input.text, senderId: sender?.id ?? null, taskId });
      taskStates.set(taskId, "running");
      return { id: taskId };
    }),
  listTasks: (agentId: string) => ({
    tasks: startedTasks
      .filter((task) => task.agentId === agentId)
      .map((task) => ({ id: task.taskId, state: taskStates.get(task.taskId) ?? "done" })),
  }),
  emit: (_name: "event", event: AgentEvent, memberId?: string) => {
    emitted.push({ event, memberId });
    for (const listener of listeners) listener(event, memberId);
    return true;
  },
  on: (_name: "event", listener: (event: AgentEvent, memberId?: string) => void) => listeners.add(listener),
  off: (_name: "event", listener: (event: AgentEvent, memberId?: string) => void) => listeners.delete(listener),
};

function makeHost(path: string, accountsOf?: LeftoverAccountsOf) {
  return createLeftoverHost({
    path,
    agents: fakeAgents,
    providerAccounts: {
      list: () => ({
        providers: [
          {
            provider: "codex",
            accounts: [DEFAULT_PROVIDER_ACCOUNT_ID, OWNER_CODEX, ADA_CODEX].map((id) => ({
              id,
              label: id === ADA_CODEX ? "Ada's Codex" : null,
              email: null,
              state: "connected" as const,
              message: null,
            })),
          },
        ],
        agents: [],
      }),
      pools: () => ({ pools: pool ? [{ provider: "codex", leftOut: pool.leftOut, inUse: null }] : [] }),
    },
    team: { configured: true, listMembers: () => members, getOwnerMemberId: () => OWNER_MEMBER },
    host: () => ({
      memberAgentLevel: () => "chat",
      pushLeftover: (memberId, event) => pushes.push({ memberId, event }),
    }),
    ownerSender: () => ({ id: OWNER_MEMBER, name: "Sam" }),
    ...(accountsOf ? { accountsOf } : {}),
  });
}

const owner = { key: OWNER_LEFTOVER_KEY, owner: true };
const ada = { key: ADA_MEMBER, owner: false };

function reminders(memberId: string, kind: LeftoverReminderEvent["kind"]) {
  return emitted.filter(
    (entry) => entry.memberId === memberId && entry.event.type === "leftover-reminder" && entry.event.kind === kind,
  );
}

async function refusal(operation: Effect.Effect<unknown, { readonly cause: unknown }>): Promise<string> {
  try {
    await runCauseEffect(operation);
  } catch (error) {
    return error instanceof Error ? error.message : String(error);
  }
  throw new Error("The operation was not refused.");
}

function accountOfAgent(agentId: string): LeftoverAccountRef {
  const agent = agents.find((candidate) => candidate.id === agentId);
  assert.ok(agent);
  return { provider: agent.provider, accountId: agent.providerAccountId ?? DEFAULT_PROVIDER_ACCOUNT_ID };
}

function senderKey(senderId: string | null): string | null {
  return senderId === OWNER_MEMBER ? OWNER_LEFTOVER_KEY : senderId;
}

const root = await mkdtemp(join(tmpdir(), "codebot-leftover-limits-"));
const host = makeHost(join(root, "leftover.json"), ownLoginsPerPerson);
const { service } = host;
const refresh = () => runCauseEffect(service.overview(owner));
const settings = (viewer: typeof owner, change: Partial<LeftoverSettings>) =>
  runCauseEffect(service.saveSettings(viewer, { ...DEFAULT_LEFTOVER_SETTINGS, ...change }));
const servers: Server[] = [];

try {
  await runCauseEffect(host.store.load());

  await step("The owner sees both people's own numbers and no tokens or emails", async () => {
    const view = await refresh();
    assert.deepEqual(
      view.people.map((person) => [person.personId, person.self]),
      [
        [OWNER_LEFTOVER_KEY, true],
        [ADA_MEMBER, false],
      ],
    );
    const sam = view.people[0];
    const adaRow = view.people[1];
    assert.ok(sam && adaRow);
    assert.deepEqual(sam.accounts.map((account) => accountKey(account)).sort(), [
      `claude:${DEFAULT_PROVIDER_ACCOUNT_ID}`,
      `codex:${OWNER_CODEX}`,
    ]);
    assert.deepEqual(adaRow.accounts.map(accountKey), [`codex:${ADA_CODEX}`]);
    assert.equal(adaRow.accounts[0]?.weekly?.leftPercent, 60);
    assert.equal(adaRow.accounts[0]?.fiveHour?.leftPercent, 90);
    assert.equal(adaRow.accounts[0]?.label, "Ada's Codex");
    const text = JSON.stringify(view);
    assert.ok(!text.includes(ADA_EMAIL) && !/token/iu.test(text));
    return { people: view.people.length, adaWeeklyLeft: adaRow.accounts[0]?.weekly?.leftPercent };
  });

  await step("A member sees only their own numbers, and can hide them from the owner", async () => {
    const own = await runCauseEffect(service.overview(ada));
    assert.deepEqual(
      own.people.map((person) => person.personId),
      [ADA_MEMBER],
    );
    await settings(ada, { hidden: true });
    const ownerView = await refresh();
    const hidden = ownerView.people.find((person) => person.personId === ADA_MEMBER);
    assert.equal(hidden?.hidden, true);
    assert.deepEqual(hidden?.accounts, []);
    const stillOwn = await runCauseEffect(service.overview(ada));
    assert.equal(stillOwn.people[0]?.accounts.length, 1);
    await settings(ada, { hidden: false });
    return { hiddenForOwner: hidden?.hidden, ownStillVisible: stillOwn.people[0]?.accounts.length };
  });

  await step("Main's default rule gives members no account, so a member's job can never use the owner's", async () => {
    const plain = makeHost(join(root, "plain.json"));
    await runCauseEffect(plain.store.load());
    const view = await runCauseEffect(plain.service.overview(owner));
    assert.equal(view.people.find((person) => person.personId === ADA_MEMBER)?.accounts.length, 0);
    const known = [{ provider: "codex" as const, accountId: ADA_CODEX }];
    assert.deepEqual(ownerHoldsHostAccounts({ key: ADA_MEMBER, name: "Ada", owner: false }, known), []);
    assert.ok((view.people.find((person) => person.self)?.accounts.length ?? 0) > 0);
    const message = await refusal(plain.service.addJob(ada, { prompt: "Tidy docs", agentId: "agent-owner" }));
    assert.equal(message, sourceText("error.team.leftoverNotOwnAccount"));
    assert.equal(startedTasks.length, 0);
    return { memberAccounts: 0, refused: message };
  });

  await step("Each person gets one reminder per reset window, on desktop and mobile", async () => {
    await refresh();
    await runCauseEffect(service.tick());
    assert.equal(reminders(ADA_MEMBER, "reminder").length, 1);
    assert.equal(reminders(OWNER_MEMBER, "reminder").length, 1);
    const adaEvent = reminders(ADA_MEMBER, "reminder")[0]?.event;
    assert.ok(adaEvent?.type === "leftover-reminder");
    assert.equal(adaEvent.provider, "codex");
    assert.equal(adaEvent.leftPercent, 60);
    assert.deepEqual(pushes.map((push) => push.memberId).sort(), [ADA_MEMBER, OWNER_MEMBER]);
    const body = notificationForLeftover(adaEvent, translateFor("en"), createFormat("en")).body;
    assert.match(body, /60% left/u);
    await runCauseEffect(service.tick());
    await runCauseEffect(service.tick());
    assert.equal(reminders(ADA_MEMBER, "reminder").length, 1, "No second reminder in the same window.");
    usage.extra[0] = limit("codex", ADA_CODEX, 10, 40, 30);
    await refresh();
    await runCauseEffect(service.tick());
    assert.equal(reminders(ADA_MEMBER, "reminder").length, 2, "A new reset window gets a new reminder.");
    return { body, pushes: pushes.length };
  });

  await step("Both rule numbers can be changed per person", async () => {
    const before = reminders(ADA_MEMBER, "reminder").length;
    await settings(ada, { minLeftPercent: 70 });
    usage.extra[0] = limit("codex", ADA_CODEX, 10, 40, 10);
    const view = await runCauseEffect(service.overview(ada));
    assert.equal(view.people[0]?.accounts[0]?.matchesRule, false);
    await runCauseEffect(service.tick());
    assert.equal(reminders(ADA_MEMBER, "reminder").length, before);
    await settings(ada, { resetWithinHours: 6 });
    const narrow = await runCauseEffect(service.overview(ada));
    assert.equal(narrow.people[0]?.accounts[0]?.matchesRule, false);
    await settings(ada, {});
    const back = await runCauseEffect(service.overview(ada));
    assert.equal(back.people[0]?.accounts[0]?.matchesRule, true);
    assert.equal(back.settings.minLeftPercent, 50);
    assert.equal(back.settings.resetWithinHours, 36);
    return { matchesAgain: true };
  });

  await step("No job may use another person's account, directly, by backup, or by pool", async () => {
    const notOwn = sourceText("error.team.leftoverNotOwnAccount");
    const results = {
      memberOnOwnerAccount: await refusal(service.addJob(ada, { prompt: "Owner account", agentId: "agent-owner" })),
      memberOnOwnerCodex: await refusal(service.addJob(ada, { prompt: "Owner codex", agentId: "agent-owner-codex" })),
      memberWithOwnerBackup: await refusal(service.addJob(ada, { prompt: "Backup", agentId: "agent-ada-backup" })),
      ownerOnMemberAccount: await refusal(service.addJob(owner, { prompt: "Borrow", agentId: "agent-ada" })),
    };
    pool = { leftOut: [DEFAULT_PROVIDER_ACCOUNT_ID] };
    const memberInSharedPool = await refusal(service.addJob(ada, { prompt: "Pool", agentId: "agent-ada" }));
    pool = { leftOut: [DEFAULT_PROVIDER_ACCOUNT_ID, OWNER_CODEX] };
    const ownPoolOnly = await runCauseEffect(service.addJob(ada, { prompt: "Pool of own", agentId: "agent-ada" }));
    await runCauseEffect(service.removeJob(ada, ownPoolOnly.jobs[0]?.id ?? ""));
    pool = null;
    for (const message of [...Object.values(results), memberInSharedPool]) assert.equal(message, notOwn);
    assert.equal(service.ownAccount(ADA_MEMBER, "agent-ada")?.accountId, ADA_CODEX);
    assert.equal(service.ownAccount(OWNER_LEFTOVER_KEY, "agent-ada"), null);
    assert.equal(startedTasks.length, 0);
    return { ...results, memberInSharedPool };
  });

  await step("Ask first: the person is asked, and the job runs on their own account when they say start", async () => {
    const asked = reminders(ADA_MEMBER, "job-ask").length;
    let view: LeftoverOverview = await runCauseEffect(
      service.addJob(ada, { prompt: "Write tests for the parser", agentId: "agent-ada" }),
    );
    assert.equal(view.jobs[0]?.state, "asking");
    assert.equal(reminders(ADA_MEMBER, "job-ask").length, asked + 1);
    assert.equal(startedTasks.length, 0, "Ask mode does not start by itself.");
    await runCauseEffect(service.tick());
    assert.equal(reminders(ADA_MEMBER, "job-ask").length, asked + 1, "Asked only once.");
    const ownerTry = await refusal(service.startJob(owner, view.jobs[0]?.id ?? ""));
    assert.equal(ownerTry, sourceText("error.team.leftoverJobNotFound"));
    view = await runCauseEffect(service.startJob(ada, view.jobs[0]?.id ?? ""));
    assert.equal(startedTasks.length, 1);
    assert.deepEqual(startedTasks[0], {
      agentId: "agent-ada",
      text: "Write tests for the parser",
      senderId: ADA_MEMBER,
      taskId: "task-1",
    });
    assert.equal(view.started[0]?.accountId, ADA_CODEX);
    assert.equal(view.jobs.length, 0);
    return { started: view.started[0] };
  });

  await step("Run by itself: the next job waits for the running one, then starts", async () => {
    await settings(ada, { jobMode: "auto" });
    await runCauseEffect(service.addJob(ada, { prompt: "Update the changelog", agentId: "agent-ada" }));
    assert.equal(startedTasks.length, 1, "One job at a time per account.");
    taskStates.set("task-1", "done");
    await runCauseEffect(service.tick());
    assert.equal(startedTasks.length, 2);
    assert.equal(startedTasks[1]?.senderId, ADA_MEMBER);
    assert.equal(reminders(ADA_MEMBER, "job-started").length, 2, "Both starts were announced.");
    taskStates.set("task-2", "done");
    return { started: startedTasks.length };
  });

  await step("No new job starts below the floor", async () => {
    usage.extra[0] = limit("codex", ADA_CODEX, 85, 40, 10);
    await refresh();
    const view = await runCauseEffect(service.addJob(ada, { prompt: "Rename files", agentId: "agent-ada" }));
    assert.equal(startedTasks.length, 2);
    assert.equal(view.jobs.length, 1);
    const message = await refusal(service.startJob(ada, view.jobs[0]?.id ?? ""));
    assert.equal(message, sourceText("error.team.leftoverBelowFloor", { floor: 20 }));
    await settings(ada, { jobMode: "auto", floorPercent: 10 });
    assert.equal(startedTasks.length, 3, "A lower floor lets it start.");
    taskStates.set("task-3", "done");
    return { refused: message };
  });

  await step("A job whose agent moved to another person's account is not started", async () => {
    usage.extra[0] = limit("codex", ADA_CODEX, 10, 40, 10);
    await refresh();
    const agent = agents[1];
    assert.ok(agent);
    taskStates.set("task-3", "running");
    const view = await runCauseEffect(service.addJob(ada, { prompt: "Later job", agentId: "agent-ada" }));
    agent.providerAccountId = OWNER_CODEX;
    taskStates.set("task-3", "done");
    await runCauseEffect(service.tick());
    const message = await refusal(service.startJob(ada, view.jobs[0]?.id ?? ""));
    agent.providerAccountId = ADA_CODEX;
    assert.equal(message, sourceText("error.team.leftoverNotOwnAccount"));
    assert.equal(startedTasks.length, 3);
    await runCauseEffect(service.removeJob(ada, view.jobs[0]?.id ?? ""));
    return { refused: message };
  });

  await step("The owner's job runs on the owner's account", async () => {
    await settings(owner, { jobMode: "auto" });
    await runCauseEffect(service.addJob(owner, { prompt: "Owner cleanup", agentId: "agent-owner" }));
    const last = startedTasks.at(-1);
    assert.equal(last?.agentId, "agent-owner");
    assert.equal(last?.senderId, OWNER_MEMBER);
    return { started: startedTasks.length };
  });

  await step("Every started job used only its own person's account", async () => {
    for (const task of startedTasks) {
      const account = accountOfAgent(task.agentId);
      assert.equal(ownership[accountKey(account)], senderKey(task.senderId), `${task.taskId} used a foreign account.`);
    }
    for (const entry of emitted) {
      if (entry.event.type !== "leftover-reminder") continue;
      const key = entry.memberId === OWNER_MEMBER ? OWNER_LEFTOVER_KEY : entry.memberId;
      const theirs = Object.entries(ownership)
        .filter(([, person]) => person === key)
        .map(([account]) => account.split(":")[0]);
      assert.ok(theirs.includes(entry.event.provider), "A notice went to a person about someone else's account.");
    }
    return { tasks: startedTasks.map((task) => ({ agent: task.agentId, person: senderKey(task.senderId) })) };
  });

  await step("The team API serves each member only their own view and refuses foreign accounts", async () => {
    const server = createServer((request, response) => {
      const url = new URL(request.url ?? "/", "http://127.0.0.1");
      const who = members.find((candidate) => candidate.id === request.headers["x-test-member"]);
      const capabilities = new Set(request.headers["x-test-capable"] === "yes" ? [LEFTOVER_LIMITS_CAPABILITY] : []);
      const json = (status: number, value: object | null) => {
        response.writeHead(status, { "content-type": "application/json" });
        response.end(JSON.stringify(value));
        return "handled" as const;
      };
      assert.ok(who);
      const context: TeamApiRequestContext = {
        request,
        response,
        method: request.method ?? "GET",
        url,
        protocol: 10,
        capabilities,
        member: who,
        token: "",
        sessionId: "",
        sessionExpiresAt: "",
        fromChrome: false,
        agentLevel: () => "chat",
        claimAgents: async () => {},
        json,
        empty: (status) => {
          response.writeHead(status);
          response.end();
          return "handled";
        },
      };
      routeLeftoverLimits(context, host.teamApi).catch((error: unknown) =>
        json(error instanceof HttpError ? error.status : 500, { error: error instanceof Error ? error.message : "" }),
      );
    });
    servers.push(server);
    await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
    const address = server.address();
    assert.ok(address !== null && typeof address === "object");
    const { port } = address;
    const post = async (
      path: string,
      who: string,
      body: Partial<LeftoverSettings> | AddLeftoverJobInput,
      capable = true,
    ) => {
      const response = await fetch(`http://127.0.0.1:${port}${path}`, {
        method: "POST",
        headers: { "content-type": "application/json", "x-test-member": who, "x-test-capable": capable ? "yes" : "no" },
        body: JSON.stringify(body),
      });
      return { status: response.status, body: await response.json() };
    };
    const adaView = await post(LEFTOVER_LIMITS_ROUTES.overview, ADA_MEMBER, {});
    assert.equal(adaView.status, 200);
    assert.deepEqual(
      adaView.body.people.map((person: { personId: string }) => person.personId),
      [ADA_MEMBER],
    );
    const ownerView = await post(LEFTOVER_LIMITS_ROUTES.overview, OWNER_MEMBER, {});
    assert.equal(ownerView.body.people.length, 2);
    const foreign = await post(LEFTOVER_LIMITS_ROUTES.addJob, ADA_MEMBER, { prompt: "Borrow", agentId: "agent-owner" });
    assert.equal(foreign.status, 409);
    const unsupported = await post(LEFTOVER_LIMITS_ROUTES.overview, ADA_MEMBER, {}, false);
    assert.equal(unsupported.status, 400);
    const bad = await post(LEFTOVER_LIMITS_ROUTES.settings, ADA_MEMBER, { minLeftPercent: 500 });
    assert.equal(bad.status, 400);
    return { member: adaView.status, foreign: foreign.status, unsupported: unsupported.status, bad: bad.status };
  });

  report.passed = true;
} finally {
  for (const open of servers) await new Promise<void>((done) => open.close(() => done()));
  await rm(root, { recursive: true, force: true });
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  process.stdout.write(`Report: ${join(OUT, "report.json")}\n`);
}
