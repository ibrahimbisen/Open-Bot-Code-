import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
  AGENT_PROVIDERS,
  agentProviderName,
  claudeLaunchFlags,
  type ProjectChat,
  type ProjectDetail,
  type ProjectProviderUse,
  projectProvidersOn,
} from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import { plugin } from "bun";
import { Effect } from "effect";
import type { AgentBrowserHost } from "../src/backend/agent/turn-lifecycle";

plugin({
  name: "provider-projects-e2e-electron-boundary",
  setup(build) {
    class Inert {}
    build.module("electron", () => ({
      loader: "object",
      exports: {
        app: { getPath: () => tmpdir(), getVersion: () => "0.0.0-e2e", isPackaged: false, on: () => undefined },
        BrowserWindow: Object.assign(class extends Inert {}, { getAllWindows: () => [] }),
        MessageChannelMain: class extends Inert {},
        Notification: Object.assign(class extends Inert {}, { isSupported: () => false }),
        clipboard: {},
        dialog: {},
        ipcMain: { handle: () => undefined, removeHandler: () => undefined, on: () => undefined },
        nativeImage: {},
        net: {},
        powerMonitor: { on: () => undefined },
        safeStorage: { isEncryptionAvailable: () => false },
        screen: {},
        session: {},
        shell: { openExternal: async () => undefined },
        systemPreferences: {},
        webContents: { getAllWebContents: () => [] },
      },
    }));
  },
});

const OUT = resolve(import.meta.dirname, "../.codebot-build/provider-projects-e2e");
const root = await mkdtemp(join(tmpdir(), "codebot-provider-projects-"));
const userData = join(root, "user-data");
const home = join(root, "home");
const repos = join(root, "repos");
const bin = join(root, "bin");
const fakeLog = join(root, "codex.jsonl");
const READER = "e2e-reader";
const SECRET = "sk-e2e-instance-secret-7f3a";

process.env.HOME = home;
process.env.USERPROFILE = home;
process.env.CODEX_HOME = join(home, ".codex");
mkdirSync(home, { recursive: true });
mkdirSync(repos, { recursive: true });
mkdirSync(bin, { recursive: true });
mkdirSync(userData, { recursive: true });

const FAKE_CODEX = `
const { appendFileSync } = require("node:fs");
if (process.argv.includes("--version")) {
  process.stdout.write("codex-cli 0.160.1\\n");
  process.exit(0);
}
const LOG = ${JSON.stringify(fakeLog)};
const log = (entry) => appendFileSync(LOG, JSON.stringify({ pid: process.pid, ...entry }) + "\\n");
log({
  method: "start",
  args: process.argv.slice(2),
  mark: process.env.INSTANCE_MARK || null,
  keyed: process.env.OPENAI_API_KEY === ${JSON.stringify(SECRET)},
  home: process.env.CODEX_HOME || null,
});
const config = { config: { mcp_servers: {} }, layers: [] };
let buffer = "";
let threads = 0;
let turns = 0;
process.stdout.on("error", (error) => {
  if (error.code === "EPIPE") process.exit(0);
  throw error;
});
const write = (message) => process.stdout.write(JSON.stringify(message) + "\\n");
const answer = (message) => {
  const params = message.params || {};
  switch (message.method) {
    case "initialize": return write({ id: message.id, result: {} });
    case "account/read": return write({ id: message.id, result: { account: { type: "chatgpt", email: process.env.INSTANCE_MARK ? "instance@example.com" : "codex@example.com" } } });
    case "account/rateLimits/read": return write({ id: message.id, result: { rateLimits: { limitId: "codex", primary: null, secondary: null }, rateLimitsByLimitId: null } });
    case "model/list": return write({ id: message.id, result: { data: [{ model: "gpt-6-luna", displayName: "GPT-6 Luna" }] } });
    case "plugin/list": return write({ id: message.id, result: { marketplaces: [] } });
    case "config/read": return write({ id: message.id, result: config });
    case "config/batchWrite": return write({ id: message.id, result: {} });
    case "thread/start":
      log({ method: "thread/start", mark: process.env.INSTANCE_MARK || null });
      return write({ id: message.id, result: { thread: { id: "thread-" + process.pid + "-" + (++threads), turns: [] } } });
    case "thread/resume":
      log({ method: "thread/resume", mark: process.env.INSTANCE_MARK || null });
      return write({ id: message.id, result: { thread: { id: params.threadId, turns: [] } } });
    case "thread/unsubscribe": return write({ id: message.id, result: { status: "Unsubscribed" } });
    case "thread/name/set": return write({ id: message.id, result: {} });
    case "thread/turns/list":
    case "thread/items/list": return write({ id: message.id, result: { data: [], nextCursor: null } });
    case "thread/read": return write({ id: message.id, result: { thread: { id: params.threadId, turns: [] } } });
    case "turn/start": {
      const turnId = "turn-" + process.pid + "-" + (++turns);
      log({ method: "turn/start", mark: process.env.INSTANCE_MARK || null });
      write({ id: message.id, result: { turn: { id: turnId, status: "inProgress", items: [] } } });
      write({ method: "turn/started", params: { threadId: params.threadId, turn: { id: turnId } } });
      return setTimeout(() => {
        write({ method: "item/completed", params: { threadId: params.threadId, turnId, item: { type: "agentMessage", id: "message-" + turnId, text: "Done.", phase: "final_answer" } } });
        write({ method: "turn/completed", params: { threadId: params.threadId, turn: { id: turnId, status: "completed" } } });
      }, 20);
    }
    case "turn/interrupt":
      write({ id: message.id, result: {} });
      return write({ method: "turn/completed", params: { threadId: params.threadId, turn: { id: params.turnId, status: "interrupted" } } });
    default:
      return write({ id: message.id, error: { code: -32601, message: "Method not found: " + message.method } });
  }
};
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buffer += chunk;
  let newline = buffer.indexOf("\\n");
  while (newline >= 0) {
    const line = buffer.slice(0, newline);
    buffer = buffer.slice(newline + 1);
    if (line) {
      const message = JSON.parse(line);
      if (message.method && message.id !== undefined) answer(message);
    }
    newline = buffer.indexOf("\\n");
  }
});
`;

async function installFakeCodex(): Promise<string> {
  await writeFile(join(bin, "stand-in.cjs"), FAKE_CODEX);
  if (process.platform === "win32") {
    const wrapper = join(bin, "codex.cmd");
    await writeFile(wrapper, `@"${process.execPath}" "%~dp0stand-in.cjs" %*\r\n`);
    return wrapper;
  }
  const wrapper = join(bin, "codex");
  await writeFile(wrapper, `#!/bin/sh\nexec "${process.execPath}" "${join(bin, "stand-in.cjs")}" "$@"\n`, {
    mode: 0o755,
  });
  return wrapper;
}

process.env.CODEBOT_CODEX_PATH = await installFakeCodex();

const { AgentService } = await import("../src/backend/agent-service");
const { AgentStore } = await import("../src/backend/agent-store");
const { runCauseEffect } = await import("../src/backend/effect-boundary");
const { MailboxStore } = await import("../src/backend/mailbox-store");
const { CodeBotDatabase } = await import("../src/backend/codebot-database");
const { SidebarLayoutStore } = await import("../src/backend/sidebar-layout-store");
const { ProjectService } = await import("../src/backend/projects/project-service");
const { ProviderAccountStore } = await import("../src/backend/agent/provider-account-store");
const { NO_PROVIDER_CREDENTIALS } = await import("../src/backend/provider-drivers");
const { createProjectProviderUseStore } = await import("../src/main/project-provider-use-store");
const { createProviderInstancePreferenceStore, providerInstanceControl, providerInstanceSecret } = await import(
  "../src/main/provider-instance-store"
);

interface Check {
  name: string;
  passed: boolean;
  detail?: string;
}

const report: { passed: boolean; checks: Check[]; unverified: string[]; error?: string } = {
  passed: false,
  checks: [],
  unverified: [
    "A real provider. A stand-in Codex app-server answers each turn and records how it was started.",
    "The desktop screens. This check drives the engine, the project service and the instance store.",
  ],
};

function pass(name: string, condition: boolean, detail?: unknown) {
  const text = detail === undefined ? undefined : typeof detail === "string" ? detail : JSON.stringify(detail);
  report.checks.push({ name, passed: condition, ...(text === undefined ? {} : { detail: text.slice(0, 600) }) });
  assert.ok(condition, text ? `${name}: ${text}` : name);
}

async function waitFor<T>(label: string, read: () => T | null | undefined | false, timeoutMs = 30_000): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = read();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`Timed out waiting for ${label}.`);
    await new Promise((done) => setTimeout(done, 25));
  }
}

interface LogEntry {
  pid: number;
  method: string;
  args?: string[];
  mark: string | null;
  keyed?: boolean;
  home?: string | null;
}

function fakeEntries(): LogEntry[] {
  if (!existsSync(fakeLog)) return [];
  return readFileSync(fakeLog, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line));
}

async function refused(label: string, effect: Effect.Effect<unknown, { readonly cause: unknown }>, text: string) {
  try {
    await runCauseEffect(effect);
    pass(label, false, "It was saved.");
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    pass(label, message.includes(text), message);
  }
}

const unused = () => Effect.die(new Error("Not used by this check."));
const agentBrowser: AgentBrowserHost = {
  listTabs: () => [],
  toolCanUseTab: () => false,
  beginTakeover: unused,
  endTakeover: () => {},
  userControlTabFor: () => null,
  awaitUserControlRelease: unused,
  resolveUploadTarget: unused,
  handleDynamicTool: unused,
  onChanged: () => () => {},
  onControlChanged: () => () => {},
  onDocumentChanged: () => () => {},
  clearControls: () => {},
  endControl: () => {},
  close: () => Effect.void,
  clearAgentSession: () => Effect.void,
  shareTab: () => undefined,
  unshareThread: () => undefined,
  agentTab: () => null,
};

const secrets = new Map<string, string>();
const credentials = {
  secret: (name: string) => secrets.get(name) ?? null,
  setSecrets: (changes: readonly (readonly [string, string | null])[]) =>
    Effect.sync(() => {
      for (const [name, value] of changes) {
        if (value === null) secrets.delete(name);
        else secrets.set(name, value);
      }
    }),
};
const instancesFile = join(userData, "codebot-provider-instances-v1.json");
const instanceStore = createProviderInstancePreferenceStore(instancesFile);
const providerUsePath = join(userData, "codebot-project-provider-use-v1.json");
const providerUse = createProjectProviderUseStore(providerUsePath);
const accountStore = new ProviderAccountStore(
  join(userData, "codebot-provider-accounts-v1.json"),
  join(userData, "provider-accounts"),
);

const database = new CodeBotDatabase(userData);
const store = new AgentStore(userData, home, database);
const mailbox = new MailboxStore(userData, store.sharedRoot, store.database);
const sidebar = new SidebarLayoutStore(join(userData, "sidebar-layout.json"));
let globallyOff: string[] = [];
const agents = new AgentService({
  store,
  mailbox,
  browser: agentBrowser,
  sidebarLayout: sidebar,
  preferredProvider: "codex",
  offProviders: AGENT_PROVIDERS.filter((provider) => provider !== "codex"),
  timezone: () => "UTC",
  providerAccounts: accountStore,
  saveProviderUse: (provider, on) =>
    Effect.sync(() => {
      globallyOff = on ? globallyOff.filter((item) => item !== provider) : [...globallyOff, provider];
    }),
  credentials: {
    ...NO_PROVIDER_CREDENTIALS,
    providerInstance: (provider, accountId) => instances.resolve(provider, accountId),
    providerInstanceRemoved: (provider, accountId) => instances.remove(provider, accountId),
  },
});
const instances = providerInstanceControl(instanceStore, credentials, () => ({
  exists: (provider, accountId) =>
    (agents.getStatus().providers ?? []).some(
      (row) => row.id === provider && (row.accounts ?? []).some((account) => account.id === accountId),
    ),
  add: (provider, label) => agents.addProviderInstance(provider, label),
  changed: (provider, accountId) => agents.providerInstanceChanged(provider, accountId),
}));
const sender = { id: READER, name: "Reader" };
let projects!: InstanceType<typeof ProjectService>;

const run = <A>(effect: Effect.Effect<A, { readonly cause: unknown }>) => runCauseEffect(effect);

async function makeRepo(name: string): Promise<string> {
  const path = join(repos, name);
  mkdirSync(path, { recursive: true });
  writeFileSync(join(path, "README.md"), `# ${name}\n`);
  return realpath(path);
}

function chatOf(chat: Pick<ProjectChat, "agentId" | "taskId">): ProjectChat {
  return projects.getChat({ agentId: chat.agentId, taskId: chat.taskId });
}

async function chatEnds(detail: ProjectDetail, text: string): Promise<ProjectChat> {
  const agent = detail.agents[0];
  assert.ok(agent, "The project has no agent.");
  const started = await run(projects.startChat({ projectId: detail.project.id, agentId: agent.id, text }, sender));
  return waitFor(`the chat "${text}" to end`, () => {
    const chat = chatOf(started);
    return chat.state === "idle" && chat.activity !== "working" ? chat : null;
  });
}

const startErrors: { agentId: string; message: string }[] = [];

async function failedMessage(detail: ProjectDetail, text: string): Promise<string> {
  const agent = detail.agents[0];
  assert.ok(agent, "The project has no agent.");
  const before = startErrors.length;
  await run(projects.startChat({ projectId: detail.project.id, agentId: agent.id, text }, sender));
  const error = await waitFor(`the message "${text}" to fail`, () =>
    startErrors.slice(before).find((entry) => entry.agentId === agent.id),
  );
  return error.message;
}

const codexRow = () => (agents.getStatus().providers ?? []).find((row) => row.id === "codex");

function setUse(projectId: string, use: ProjectProviderUse) {
  return run(projects.setProviderUse({ projectId, providerUse: use }));
}

try {
  await run(accountStore.load());
  await run(instanceStore.load());
  await run(providerUse.load());
  await run(sidebar.initialize());
  await run(agents.initialize());
  projects = new ProjectService({
    database,
    agents,
    readerId: () => READER,
    isProtectedFolder: async () => false,
    providerUse,
  });
  await run(projects.start());
  agents.on("event", (event) => {
    if (event.type === "error" && event.code === "delivery_start_failed" && event.agentId)
      startErrors.push({ agentId: event.agentId, message: event.message });
  });
  await waitFor("Codex to connect", () => codexRow()?.state === "available");

  pass(
    "Claude launch arguments become SDK flags, and a bare value is refused",
    JSON.stringify(claudeLaunchFlags(["--debug", "--setting-sources=user", "--add-dir", "/tmp"])) ===
      JSON.stringify({ debug: null, "setting-sources": "user", "add-dir": "/tmp" }) &&
      claudeLaunchFlags(["value"]) === null,
  );

  await refused(
    "An instance may not set the home folder of its account",
    instances.set({
      provider: "codex",
      accountId: null,
      label: "Bad",
      variables: [{ name: "CODEX_HOME", value: "/tmp/x", sensitive: false }],
      cliPath: null,
      launchArguments: [],
    }),
    sourceText("error.provider.environmentNameReserved", { name: "CODEX_HOME" }),
  );
  await refused(
    "An instance CLI path must be an absolute path to a file",
    instances.set({
      provider: "codex",
      accountId: null,
      variables: [],
      cliPath: "bin/codex",
      launchArguments: [],
    }),
    sourceText("error.provider.instanceCliPathInvalid", { path: "bin/codex" }),
  );
  await refused(
    "Grok instances do not take launch arguments",
    instances.set({ provider: "grok", accountId: null, variables: [], cliPath: null, launchArguments: ["--x"] }),
    sourceText("error.provider.instanceArgumentsUnsupported", { provider: agentProviderName("grok") }),
  );
  await refused(
    "Claude launch arguments must be flags",
    instances.set({ provider: "claude", accountId: null, variables: [], cliPath: null, launchArguments: ["oops"] }),
    sourceText("error.provider.instanceArgumentsInvalid"),
  );
  pass("A refused instance adds no account", (codexRow()?.accounts ?? []).length === 1, codexRow()?.accounts);

  const created = await run(
    instances.set({
      provider: "codex",
      accountId: null,
      label: "Staging",
      variables: [
        { name: "INSTANCE_MARK", value: "staging", sensitive: false },
        { name: "OPENAI_API_KEY", value: SECRET, sensitive: true },
      ],
      cliPath: process.env.CODEBOT_CODEX_PATH ?? null,
      launchArguments: ["--profile", "staging"],
    }),
  );
  const instanceId = created.accountId;
  pass(
    "A new instance is a new account of the provider with its name",
    (codexRow()?.accounts ?? []).some((account) => account.id === instanceId && account.label === "Staging"),
    codexRow()?.accounts,
  );
  pass(
    "The sensitive value of an instance is only in the secret storage",
    secrets.get(providerInstanceSecret("codex", instanceId, "OPENAI_API_KEY")) === SECRET &&
      !readFileSync(instancesFile, "utf8").includes(SECRET) &&
      created.variables.every((variable) => !variable.value.includes(SECRET)),
  );
  await waitFor("the instance to sign in", () =>
    codexRow()?.accounts?.find((account) => account.id === instanceId && account.state === "connected"),
  );
  const instanceStart = fakeEntries().find((entry) => entry.method === "start" && entry.mark === "staging");
  pass(
    "The instance starts its CLI with its own variables, key, home folder and launch arguments",
    instanceStart !== undefined &&
      instanceStart.keyed === true &&
      instanceStart.home !== process.env.CODEX_HOME &&
      JSON.stringify(instanceStart.args?.slice(0, 3)) === JSON.stringify(["app-server", "--profile", "staging"]),
    instanceStart,
  );
  pass(
    "The default instance keeps the shared setup",
    fakeEntries().some((entry) => entry.method === "start" && entry.mark === null && entry.keyed === false),
  );

  const kept = await run(
    instances.set({
      provider: "codex",
      accountId: instanceId,
      variables: [
        { name: "INSTANCE_MARK", value: "staging", sensitive: false },
        { name: "OPENAI_API_KEY", value: null, sensitive: true },
      ],
      cliPath: null,
      launchArguments: ["--profile", "staging"],
    }),
  );
  pass(
    "Saving an instance without a new secret keeps the stored secret",
    kept.variables.some((variable) => variable.name === "OPENAI_API_KEY" && variable.stored) &&
      instances.resolve("codex", instanceId)?.variables.OPENAI_API_KEY === SECRET &&
      instances.resolve("codex", instanceId)?.revision === "2",
  );

  const repo = await makeRepo("shop");
  const project = await run(
    projects.create({ name: "Shop", mainFolder: repo, agents: [{ name: "Ada", role: "Builder" }] }, "owner-1"),
  );
  const projectId = project.project.id;
  const ada = project.agents[0];
  assert.ok(ada, "The project has no agent.");
  await run(agents.updateAgent({ agentId: ada.id, providerAccountId: instanceId }, undefined, false));
  const startsBefore = fakeEntries().filter((entry) => entry.method === "turn/start" && entry.mark === "staging");
  const first = await chatEnds(project, "Use the staging instance.");
  pass(
    "A project agent on an instance runs its turn in the process of that instance",
    first.error === null &&
      fakeEntries().filter((entry) => entry.method === "turn/start" && entry.mark === "staging").length >
        startsBefore.length,
    first,
  );

  const accountOff = await setUse(projectId, { providers: {}, offAccounts: { codex: [instanceId] } });
  pass(
    "A project can turn off one instance of a provider",
    JSON.stringify(accountOff.project.providerUse?.offAccounts.codex) === JSON.stringify([instanceId]),
  );
  const blockedAccount = await failedMessage(project, "This must wait for the instance.");
  pass(
    "An agent on an instance that is off in its project gets a clear message and its turn does not start",
    blockedAccount ===
      sourceText("error.project.accountOff", { provider: agentProviderName("codex"), project: "Shop" }),
    blockedAccount,
  );

  const providerOff = await setUse(projectId, { providers: { codex: "off" }, offAccounts: {} });
  pass(
    "A project can turn a provider off",
    providerOff.project.providerUse?.providers.codex === "off" && projectProvidersOn(projects.list()).size === 0,
  );
  const turnsBefore = fakeEntries().filter((entry) => entry.method === "turn/start").length;
  const blocked = await failedMessage(project, "This must not run.");
  pass(
    "An agent of a project where its provider is off gets a clear message and starts no turn",
    blocked === sourceText("error.project.providerOff", { provider: agentProviderName("codex"), project: "Shop" }) &&
      fakeEntries().filter((entry) => entry.method === "turn/start").length === turnsBefore,
    blocked,
  );
  pass("Codex stays on for the rest of the app", codexRow()?.off !== true && codexRow()?.state === "available");

  await refused(
    "A broken provider choice is refused",
    projects.setProviderUse({
      projectId,
      providerUse: JSON.parse('{"providers":{"acp":"on"},"offAccounts":{}}'),
    }),
    sourceText("error.project.providerUseInvalid"),
  );

  await setUse(projectId, { providers: { codex: "on" }, offAccounts: {} });
  await run(agents.setProviderOn("codex", false));
  pass(
    "With the app setting off, a project that turns Codex on keeps it running",
    codexRow()?.off === true && globallyOff.includes("codex") && agents.projectProvidersOn().has("codex"),
    codexRow(),
  );
  await run(agents.updateAgent({ agentId: ada.id, providerAccountId: null }, undefined, false));
  const forced = await chatEnds(project, "Run while the app setting is off.");
  pass("The project agent still runs while the app setting is off", forced.error === null, forced);

  const reread = createProjectProviderUseStore(providerUsePath);
  await run(reread.load());
  pass(
    "The project choice is saved to its file",
    reread.get(projectId)?.providers.codex === "on",
    readFileSync(providerUsePath, "utf8"),
  );

  await setUse(projectId, { providers: {}, offAccounts: {} });
  await waitFor("Codex to stop when no project keeps it on", () => !agents.projectProvidersOn().has("codex"));
  pass("Without the project choice the app setting applies again", codexRow()?.off === true);
  await run(agents.setProviderOn("codex", true));

  await run(projects.delete(projectId));
  const afterDelete = createProjectProviderUseStore(providerUsePath);
  await run(afterDelete.load());
  pass("Deleting a project removes its provider choice", afterDelete.get(projectId) === undefined);

  await run(agents.removeProviderAccount("codex", instanceId));
  pass(
    "Removing an instance removes its setup and its secret",
    instances.resolve("codex", instanceId) === null &&
      secrets.size === 0 &&
      !readFileSync(instancesFile, "utf8").includes(instanceId),
  );

  report.passed = true;
} catch (error) {
  report.error = error instanceof Error ? (error.stack ?? error.message) : String(error);
  process.exitCode = 1;
} finally {
  projects?.stop();
  await runCauseEffect(agents.stop()).catch(() => {});
  database.close();
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  await rm(root, { recursive: true, force: true }).catch(() => {});
  process.stdout.write(`${report.passed ? "PASS" : "FAIL"} ${join(OUT, "report.json")}\n`);
  if (report.error) process.stdout.write(`${report.error.split(SECRET).join("[secret]")}\n`);
}
