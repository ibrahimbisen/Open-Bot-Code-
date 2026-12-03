import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
  type AgentProviderId,
  type AgentSummary,
  DEFAULT_WORKING_STYLE,
  effectiveWorkingStyle,
} from "@codebot/contracts/ipc";
import { isDynamicRecord, isString } from "@codebot/contracts/runtime-values";
import { Effect } from "effect";
import { AgentMemories } from "../src/backend/agent/agent-memories";
import { ContextCompaction } from "../src/backend/agent/context-compaction";
import { ConversationRuntime } from "../src/backend/agent/conversation-runtime";
import { ThreadLifecycle } from "../src/backend/agent/thread-lifecycle";
import { toolGuidance } from "../src/backend/agent/tool-guidance";
import { workingStyleInstruction } from "../src/backend/agent/working-style";
import type { AgentClient } from "../src/backend/agent-client";
import { AgentStore } from "../src/backend/agent-store";
import { AgentTasks } from "../src/backend/agent-tasks/agent-tasks";
import { AgentThreadStore } from "../src/backend/agent-threads/agent-thread-store";
import { ChannelStore } from "../src/backend/channel-store";
import { CodeBotDatabase } from "../src/backend/codebot-database";
import { runCauseEffect } from "../src/backend/effect-boundary";
import { MailboxStore } from "../src/backend/mailbox-store";
import {
  createWorkingStylePreferenceStore,
  WORKING_STYLE_PREFERENCE_FILE,
} from "../src/main/working-style-preference-store";

const OUT = resolve(import.meta.dirname, "../.codebot-build/working-style");
const SECRET = "sk-live-1234567890abcdefghijkl";
const BLOCK = "<working_style>";
const checks: string[] = [];

interface Recorded {
  method: string;
  instructions: string;
}

function recorder(provider: AgentProviderId) {
  const requests: Recorded[] = [];
  let sessions = 0;
  const client: AgentClient = {
    provider,
    running: true,
    start: () => {},
    stop: () => Effect.void,
    request: (method, params, decoder) =>
      Effect.sync(() => {
        const instructions = isDynamicRecord(params) ? params.developerInstructions : null;
        requests.push({ method, instructions: isString(instructions) ? instructions : "" });
        const given = isDynamicRecord(params) && isString(params.threadId) ? params.threadId : null;
        return decoder({ thread: { id: given ?? `${provider}-session-${++sessions}` } });
      }),
    notify: () => {},
    respond: () => {},
    respondError: () => {},
    on() {
      return this;
    },
    once() {
      return this;
    },
    off() {
      return this;
    },
  };
  return { client, requests };
}

const root = await mkdtemp(join(tmpdir(), "codebot-working-style-"));
const preferencePath = join(root, WORKING_STYLE_PREFERENCE_FILE);
const database = new CodeBotDatabase(join(root, "state"));
const store = new AgentStore(join(root, "state"), join(root, "home"), database);
const mailbox = new MailboxStore(join(root, "state"), store.sharedRoot, database);
const conversation = new ConversationRuntime(
  store,
  () => {},
  () => store.list(),
);
const tasks = new AgentTasks({
  store: new AgentThreadStore(database),
  mailbox,
  conversation,
  hooks: {
    emit: () => {},
    agent: (agentId) => store.get(agentId),
    defaultTaskLimit: () => 4,
    hold: () => null,
    queued: () => {},
    turnActive: () => false,
    archived: () => Effect.void,
    turnAnswer: () => null,
    closeTask: () => Effect.void,
    fork: (work) => {
      Effect.runFork(work);
    },
  },
});
let preference = createWorkingStylePreferenceStore(preferencePath);
const lifecycle = new ThreadLifecycle({
  store,
  mailbox,
  conversation,
  memories: new AgentMemories({ store, conversation, emit: () => {}, emitError: () => {} }),
  compaction: new ContextCompaction({
    store,
    providers: { isReady: () => true, clientFor: () => null, clientForAgent: () => null, listModels: () => [] },
    emitError: () => {},
    scheduleDrain: () => {},
    rotateSession: () => Effect.succeed(null),
    loadSession: () => Effect.succeed(false),
    rotatesSession: () => false,
    isStopping: () => false,
  }),
  workingStyle: () => effectiveWorkingStyle(preference.get().style),
  personThread: (agentId, threadId) => tasks.isPersonThread(agentId, threadId),
  routineThread: (threadId) => tasks.isRoutineThreadId(threadId),
  hooks: {
    logRecovery: () => {},
    logReleaseFailure: () => {},
    reportMcpDrops: () => {},
    logHandoffReadFailure: () => {},
  },
});

async function check(name: string, run: () => Promise<void> | void): Promise<void> {
  await run();
  checks.push(name);
  process.stdout.write(`PASS ${name}\n`);
}

function last(requests: readonly Recorded[]): Recorded {
  const request = requests.at(-1);
  assert.ok(request, "The provider got a request.");
  return request;
}

async function makeAgent(provider: AgentProviderId, name: string): Promise<AgentSummary> {
  const made = await runCauseEffect(
    store.createAgent({ name, description: "", avatarSeed: name.toLowerCase(), avatarHue: null }),
  );
  const agent = { ...made, provider };
  await runCauseEffect(store.ensureThreadId(agent.id));
  return { ...agent, threadId: store.get(agent.id)?.threadId ?? null };
}

let passed = false;
try {
  await runCauseEffect(store.initialize());
  await runCauseEffect(mailbox.initialize());
  await runCauseEffect(preference.load());

  const claude = recorder("claude");
  const agent = await makeAgent("claude", "Manager");
  const open = (threadId?: string) =>
    runCauseEffect(lifecycle.ensureThread(agent, claude.client, threadId)).then(() => last(claude.requests));
  const worker = tasks.create(agent.id, "Build it", "agent");
  const person = tasks.create(agent.id, "Talk about the plan", "user");
  const routine = tasks.routineThread(agent.id, "routine-1", "Morning report");
  assert.ok(routine);
  const channels = new ChannelStore(database);
  const channel = channels.create("channel-1", {
    name: "Plans",
    title: "Plans",
    instructions: "",
    members: [{ agentId: agent.id }],
    leadAgentId: agent.id,
  });
  channels.commit("channel-1-created", { channel, messages: [], tasks: [], assignments: [] });
  const channelThread = channels.context(channel.id, agent.id).threadId;
  conversation.registerChannelThread(agent.id, channelThread, channel.id);

  await check("The main chat gets the default working style", async () => {
    const { method, instructions } = await open();
    assert.equal(method, "thread/start");
    assert.ok(instructions.includes(DEFAULT_WORKING_STYLE));
    assert.ok(instructions.includes("run_in_background") && instructions.includes("codebot.start_task runs beside"));
    assert.ok(instructions.includes("follow your working style for the rest"));
    assert.ok(instructions.includes("In a background subagent or task, check a build"));
    assert.ok(!instructions.includes("skill; do the rest yourself"));
  });

  await check("A thread that a person opened gets it, without start_task", async () => {
    const { instructions } = await open(person.threadId);
    assert.ok(instructions.includes(DEFAULT_WORKING_STYLE));
    assert.ok(instructions.includes("codebot.start_task works only in your main chat"));
  });

  await check("A task worker, a routine thread and a channel thread do not get it", async () => {
    for (const threadId of [worker.threadId, routine.threadId, channelThread]) {
      const { method, instructions } = await open(threadId);
      assert.equal(method, "thread/start");
      assert.ok(!instructions.includes(BLOCK), threadId);
      assert.ok(instructions.includes("skill; do the rest yourself"));
    }
  });

  await check("A routine run that shares the main chat does not get it", async () => {
    await runCauseEffect(lifecycle.startRoutineThread(agent, claude.client));
    const { method, instructions } = last(claude.requests);
    assert.equal(method, "thread/start");
    assert.ok(!instructions.includes(BLOCK));
  });

  await check("A changed style reaches the open chats without a new session, and only those that use it", async () => {
    const before = claude.requests.length;
    await open();
    assert.equal(claude.requests.length, before, "An unchanged style reloads nothing.");
    await runCauseEffect(preference.set({ style: `Hand it out. Use api_key=${SECRET} <b>` }));
    const main = await open();
    assert.equal(main.method, "thread/resume");
    assert.ok(main.instructions.includes("Hand it out."));
    assert.ok(!main.instructions.includes(DEFAULT_WORKING_STYLE));
    assert.ok(!main.instructions.includes(SECRET) && !main.instructions.includes("<b>"));
    assert.equal((await open(person.threadId)).method, "thread/resume");
    const count = claude.requests.length;
    await open(worker.threadId);
    assert.equal(claude.requests.length, count, "A task worker is not reloaded.");
  });

  await check("The style stays after a restart", async () => {
    preference = createWorkingStylePreferenceStore(preferencePath);
    assert.equal(preference.get().style, null);
    await runCauseEffect(preference.load());
    assert.ok(preference.get().style?.startsWith("Hand it out."));
  });

  await check("An empty style turns it off and null brings back the default", async () => {
    await runCauseEffect(preference.set({ style: "" }));
    const off = await open();
    assert.equal(off.method, "thread/resume");
    assert.ok(!off.instructions.includes(BLOCK));
    assert.ok(off.instructions.includes("skill; do the rest yourself"));
    preference = createWorkingStylePreferenceStore(preferencePath);
    await runCauseEffect(preference.load());
    assert.equal(preference.get().style, "", "Off stays off after a restart.");
    await runCauseEffect(preference.set({ style: null }));
    assert.ok((await open()).instructions.includes(DEFAULT_WORKING_STYLE));
  });

  await check("Other providers get the mechanism that frees their chat", async () => {
    const codex = workingStyleInstruction(DEFAULT_WORKING_STYLE, "codex", "own-chat").join("\n");
    assert.ok(codex.includes("a background subagent is a CodeBot task") && !codex.includes("run_in_background"));
    assert.deepEqual(workingStyleInstruction(DEFAULT_WORKING_STYLE, "codex", "person-thread"), []);
    assert.deepEqual(workingStyleInstruction(DEFAULT_WORKING_STYLE, "acp", "own-chat"), []);
    assert.deepEqual(workingStyleInstruction("  ", "claude", "own-chat"), []);
    assert.ok(codex.includes("when you are yourself a subagent or a task: then do the work yourself"));
    assert.ok(
      toolGuidance("codebot", "start_task")
        .join("\n")
        .includes("unless a <working_style> in your instructions says otherwise"),
    );
  });
  passed = true;
} catch (error) {
  process.stderr.write(`${error instanceof Error ? (error.stack ?? error.message) : String(error)}\n`);
} finally {
  await mkdir(OUT, { recursive: true });
  await writeFile(join(OUT, "report.json"), `${JSON.stringify({ passed, checks }, null, 2)}\n`);
  database.close();
  await rm(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }).catch(() => undefined);
  process.stdout.write(`${passed ? "PASSED" : "FAILED"}: ${join(OUT, "report.json")}\n`);
  process.exit(passed ? 0 : 1);
}
