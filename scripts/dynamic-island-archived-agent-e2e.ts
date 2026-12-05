import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import type {
  AgentDockPresentation,
  DynamicIslandAction,
  DynamicIslandPresentation,
  UpdateAgentInput,
} from "@codebot/contracts/ipc";
import { createCodeBotLogger } from "@codebot/logging";
import { type Browser, chromium, type Page } from "playwright-core";
import { InspectorClient } from "./dev-automation/inspector-client";
import { readScriptArguments } from "./script-arguments";

const USAGE = `Usage: bun scripts/dynamic-island-archived-agent-e2e.ts --debug-port=<port> --inspector-port=<port> --archived-agent=<id> --shown-agent=<id>

Drives a running development app that has its own profile, was started with
--remote-debugging-port=<debug port> and --inspect=127.0.0.1:<inspector port>, and uses a fake Codex CLI
(scripts/dev-automation/bench-fake-codex.ts). The two agents must exist. The script archives the first
agent in the sidebar, loads the page again, makes both agents reply, uses the reply box and Open chat
of the Dynamic Island, and writes .codebot-build/dynamic-island-archived-agent/report.json. Do not point
it at a profile that has real chats.`;

const OUT = resolve(import.meta.dirname, "../.codebot-build/dynamic-island-archived-agent");
const STEP_MS = 90_000;
const SETTLE_SAMPLES = 15;
const SAMPLE_MS = 200;
const SERVER_ID = "local";
const ARCHIVED_KEY = `codebot:archived-agents:${SERVER_ID}`;
const logger = createCodeBotLogger("dynamic-island-archived-agent-e2e");

interface Check {
  name: string;
  passed: boolean;
  detail?: string;
}

interface ChatState {
  unread: number;
  running: boolean;
  lastAgentMessageId: string | null;
  userTexts: string[];
}

const parsed = readScriptArguments({
  usage: USAGE,
  options: {
    "debug-port": { type: "string" },
    "inspector-port": { type: "string" },
    "archived-agent": { type: "string" },
    "shown-agent": { type: "string" },
  },
});
if (!parsed) process.exit(0);
const debugPort = Number(parsed.values["debug-port"]);
const inspectorPort = Number(parsed.values["inspector-port"]);
const archivedAgent = parsed.values["archived-agent"] ?? "";
const shownAgent = parsed.values["shown-agent"] ?? "";
assert.ok(Number.isInteger(debugPort) && Number.isInteger(inspectorPort), USAGE);
assert.ok(archivedAgent.length > 0 && shownAgent.length > 0 && archivedAgent !== shownAgent, USAGE);

const checks: Check[] = [];
const notes: string[] = [];
const islandSeen: DynamicIslandPresentation[] = [];

async function check(name: string, action: () => Promise<void>): Promise<void> {
  try {
    await action();
    checks.push({ name, passed: true });
    logger.info(`ok: ${name}`);
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    checks.push({ name, passed: false, detail });
    logger.error(`FAILED: ${name}: ${detail}`);
  }
}

async function until<T>(label: string, read: () => Promise<T>, ready: (value: T) => boolean, timeoutMs = STEP_MS) {
  const deadline = Date.now() + timeoutMs;
  let last: T | undefined;
  for (;;) {
    try {
      last = await read();
      if (ready(last)) return last;
    } catch {}
    if (Date.now() > deadline) throw new Error(`Timed out: ${label}. Last value: ${JSON.stringify(last)}`);
    await new Promise((next) => setTimeout(next, SAMPLE_MS));
  }
}

const main = await InspectorClient.connect(inspectorPort);
let browser: Browser = await chromium.connectOverCDP(`http://127.0.0.1:${debugPort}`);

function mainPage(): Page {
  const page = browser
    .contexts()
    .flatMap((context) => context.pages())
    .find((candidate) => {
      const url = candidate.url();
      const app = url.startsWith("codebot-app://app/") || /^http:\/\/(127\.0\.0\.1|localhost):/.test(url);
      return app && !url.includes("helper.html") && !url.includes("window=") && !url.includes("surface=");
    });
  assert.ok(page, "The main window page is not open.");
  return page;
}

let page = mainPage();
const origin = page.url().match(/^[a-z-]+:\/\/[^/]+/)?.[0] ?? page.url();
const WINDOW = `require("electron").BrowserWindow.getAllWindows().find((w) => { const u = w.webContents.getURL(); return u.startsWith(${JSON.stringify(origin)}) && !u.includes("helper.html") && !u.includes("window=") && !u.includes("surface="); })`;
const ISLAND = `require("electron").webContents.getAllWebContents().find((c) => c.getURL().includes("surface=dynamic-island"))`;

async function inMain(statement: string): Promise<void> {
  await main.evaluate(`(() => { const w = ${WINDOW}; if (!w) throw new Error("no main window"); ${statement}; })()`);
}

async function inIsland(expression: string): Promise<string | null> {
  const value = await main.evaluate(
    `(() => { const island = ${ISLAND}; if (!island) throw new Error("no Dynamic Island window"); return island.executeJavaScript(${JSON.stringify(expression)}); })()`,
  );
  return typeof value === "string" ? value : null;
}

async function island(): Promise<DynamicIslandPresentation> {
  const value = await inIsland("window.codebot.dynamicIsland.getPresentation().then((p) => JSON.stringify(p))");
  assert.ok(value !== null, "The Dynamic Island gave no presentation.");
  const presentation: DynamicIslandPresentation = JSON.parse(value);
  islandSeen.push(presentation);
  return presentation;
}

function islandAgentIds(presentation: DynamicIslandPresentation): string[] {
  if (presentation.mode === "message") return [presentation.message.agent.id];
  if (presentation.mode === "working") return presentation.working.map((entry) => entry.agent.id);
  if (presentation.mode === "idle") return [];
  return [presentation.item.agent.id];
}

async function performIslandAction(action: DynamicIslandAction): Promise<void> {
  await inIsland(`window.codebot.dynamicIsland.performAction(${JSON.stringify(action)}).then(() => null)`);
}

async function chatState(agentId: string): Promise<ChatState> {
  return page.evaluate(async (id) => {
    const conversation = await window.codebot.agent.readConversation(id);
    const agentMessages = conversation.messages.filter(
      (message) =>
        message.author === "assistant" &&
        (message.itemType === undefined || message.itemType === "agentMessage" || message.itemType === "final_answer"),
    );
    return {
      unread: conversation.readState?.unreadCount ?? 0,
      running: conversation.activeTurnId !== null || conversation.messages.some((m) => m.status === "streaming"),
      lastAgentMessageId: agentMessages.at(-1)?.id ?? null,
      userTexts: conversation.messages.filter((message) => message.author === "user").map((message) => message.text),
    };
  }, agentId);
}

async function openedChat(): Promise<string | null> {
  return page.evaluate(
    () => document.querySelector('[aria-pressed="true"] .agent-row-name')?.textContent?.trim() ?? null,
  );
}

async function openChat(name: string): Promise<void> {
  await page.evaluate((wanted) => {
    const row = [...document.querySelectorAll(".agent-row-name")].find((entry) => entry.textContent?.trim() === wanted);
    row?.closest("button")?.click();
  }, name);
  await until(`chat ${name} is open`, openedChat, (opened) => opened === name);
}

async function sidebarNames(): Promise<string[]> {
  return page.evaluate(() =>
    [...document.querySelectorAll(".agent-row-name")].map((row) => row.textContent?.trim() ?? ""),
  );
}

async function agentName(agentId: string): Promise<string> {
  const agents = await page.evaluate(() => window.codebot.agent.listAgents());
  const agent = agents.find((candidate) => candidate.id === agentId);
  assert.ok(agent, `Agent ${agentId} does not exist.`);
  return agent.name;
}

async function useFakeCodex(agentIds: string[]): Promise<void> {
  const models = await until(
    "the fake Codex models are listed",
    () => page.evaluate(() => window.codebot.agent.listModels()),
    (listed) => listed.some((model) => model.provider === "codex"),
  );
  const choice = models.find((model) => model.provider === "codex");
  assert.ok(choice);
  const reasoningEffort = choice.supportedReasoningEfforts.includes("low") ? "low" : choice.defaultReasoningEffort;
  for (const agentId of agentIds) {
    const input: UpdateAgentInput = { agentId, provider: "codex", model: choice.id, reasoningEffort };
    await page.evaluate((update) => window.codebot.agent.updateAgent(update).then(() => null), input);
  }
}

async function send(agentId: string, text: string): Promise<void> {
  await page.evaluate((input) => window.codebot.agent.sendMessage(input).then(() => null), { agentId, text });
}

async function replyOf(agentId: string, before: ChatState, during?: () => Promise<void>): Promise<ChatState> {
  return until(
    `agent ${agentId} replies`,
    async () => {
      await during?.();
      return chatState(agentId);
    },
    (state) =>
      !state.running && state.lastAgentMessageId !== null && state.lastAgentMessageId !== before.lastAgentMessageId,
  );
}

async function settledIsland(): Promise<DynamicIslandPresentation[]> {
  const seen: DynamicIslandPresentation[] = [];
  for (let sample = 0; sample < SETTLE_SAMPLES; sample += 1) {
    seen.push(await island());
    await new Promise((next) => setTimeout(next, SAMPLE_MS));
  }
  return seen;
}

function assertArchivedAbsent(label: string, seen: readonly DynamicIslandPresentation[]): void {
  const shown = seen.filter((presentation) => islandAgentIds(presentation).includes(archivedAgent));
  assert.equal(shown.length, 0, `${label}: the island showed the archived agent: ${JSON.stringify(shown[0])}`);
}

async function dockAgentIds(): Promise<string[] | null> {
  const value = await main.evaluate(
    `(() => { const dock = require("electron").webContents.getAllWebContents().find((c) => c.getURL().includes("surface=agent-dock")); return dock ? dock.executeJavaScript("window.codebot.agentDock.getPresentation().then((p) => JSON.stringify(p))") : null; })()`,
  );
  if (typeof value !== "string") return null;
  const presentation: AgentDockPresentation | null = JSON.parse(value);
  if (!presentation) return [];
  return [
    ...presentation.seats.flatMap((seat) => (seat.kind === "agent" ? [seat.agent.id] : [])),
    ...presentation.available.map((agent) => agent.id),
  ];
}

async function reloadMainPage(): Promise<void> {
  const before = await page.evaluate(() => performance.timeOrigin);
  await inMain("w.webContents.reload()");
  await until(
    "the main page loads again",
    async () => {
      await browser.close().catch(() => undefined);
      browser = await chromium.connectOverCDP(`http://127.0.0.1:${debugPort}`);
      page = mainPage();
      return page.evaluate(() => ({
        origin: performance.timeOrigin,
        rows: document.querySelectorAll(".agent-row-name").length,
      }));
    },
    (state) => state.origin !== before && state.rows > 0,
  );
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
}

mkdirSync(OUT, { recursive: true });
await until("the workspace shows agents", sidebarNames, (names) => names.length > 0);
const archivedName = await agentName(archivedAgent);
const shownName = await agentName(shownAgent);
const islandOpen = (await main.evaluate(`Boolean(${ISLAND})`)) === true;
assert.ok(
  islandOpen,
  "No Dynamic Island window is open. Turn on the island in Settings or use a computer that shows it.",
);
await useFakeCodex([archivedAgent, shownAgent]);
await openChat(shownName);

await check("the archived agent has an unread reply from before the page loaded", async () => {
  const state = await chatState(archivedAgent);
  if (state.unread > 0) {
    notes.push(`the archived agent already had ${state.unread} unread reply`);
    return;
  }
  await page.evaluate((key) => window.localStorage.setItem(key, "[]"), ARCHIVED_KEY);
  await send(archivedAgent, "Reply once so that this chat has an unread reply.");
  const after = await replyOf(archivedAgent, state);
  assert.ok(after.unread > 0, "the reply of the archived agent is not unread");
});

await check("the agent is archived and the page loads again", async () => {
  await page.evaluate(({ key, agentId }) => window.localStorage.setItem(key, JSON.stringify([agentId])), {
    key: ARCHIVED_KEY,
    agentId: archivedAgent,
  });
  await reloadMainPage();
  await until("the sidebar loads", sidebarNames, (names) => names.includes(shownName));
  const names = await sidebarNames();
  assert.ok(!names.includes(archivedName), `the sidebar still lists ${archivedName}`);
  assert.ok((await chatState(archivedAgent)).unread > 0, "the archived chat has no unread reply");
});

await check("the island does not show the old unread reply of the archived agent", async () => {
  assertArchivedAbsent("after the page load", await settledIsland());
});

await check("the agent dock does not seat or offer the archived agent", async () => {
  const ids = await until(
    "the dock lists the shown agent",
    dockAgentIds,
    (listed) => listed === null || listed.includes(shownAgent),
  );
  if (ids === null) {
    notes.push("No agent dock window is open; the dock was not read.");
    return;
  }
  assert.ok(!ids.includes(archivedAgent), "the dock seats or offers the archived agent");
});

await check("a new reply of a shown agent shows in the island with its unread count", async () => {
  await inMain("w.hide()");
  const before = await chatState(shownAgent);
  await send(shownAgent, "Reply once so that the island shows the reply.");
  await replyOf(shownAgent, before);
  const presentation = await until(
    "the island shows the reply",
    island,
    (value) => value.mode === "message" && value.message.agent.id === shownAgent,
  );
  assert.ok(presentation.mode === "message");
  assert.ok(presentation.unreadCount >= 1, `unread count ${presentation.unreadCount}`);
  assert.ok(presentation.message.text.trim().length > 0, "the island message has no text");
});

const MESSAGE_TIME = `JSON.stringify((() => { const time = document.querySelector(".dynamic-island-message-first-panel time, .island-board-reply .island-board-time"); return time ? { datetime: time.getAttribute("datetime"), text: time.textContent?.trim() ?? "" } : null; })())`;
const TOGGLE_ISLAND = (expanded: boolean) =>
  `(() => { const toggle = document.querySelector(".dynamic-island-toggle"); if (toggle && (toggle.getAttribute("aria-expanded") === "true") !== ${expanded}) toggle.click(); return null; })()`;

async function islandMessageTime(): Promise<{ datetime: string | null; text: string } | null> {
  const value = await inIsland(MESSAGE_TIME);
  return value === null ? null : JSON.parse(value);
}

await check("the island message shows its real time, not a fixed now", async () => {
  const presentation = await island();
  assert.ok(presentation.mode === "message" && presentation.message.agent.id === shownAgent);
  const createdAt = presentation.message.createdAt;
  await inIsland(TOGGLE_ISLAND(true));
  try {
    const fresh = await until(
      "the island card shows the message time",
      islandMessageTime,
      (time) => time?.datetime === createdAt,
    );
    const freshAgeMs = Date.now() - Date.parse(createdAt);
    if (freshAgeMs < 50_000) assert.equal(fresh?.text, "now", `a ${freshAgeMs} ms old message shows ${fresh?.text}`);
    const older = await until(
      "the card of the older message shows its clock time",
      islandMessageTime,
      (time) => time?.datetime === createdAt && time.text !== "now" && /\d/.test(time.text),
    );
    assert.ok(Date.now() - Date.parse(createdAt) >= 60_000, "the time changed before the message was one minute old");
    notes.push(`message time: "${fresh?.text}" at first, "${older?.text}" after one minute`);
  } finally {
    await inIsland(TOGGLE_ISLAND(false));
  }
});

await check("the reply box of the island sends a message to the shown agent", async () => {
  const before = await chatState(shownAgent);
  const text = `Island reply ${randomUUID().slice(0, 8)}`;
  await performIslandAction({
    type: "send-message",
    serverId: SERVER_ID,
    agentId: shownAgent,
    text,
    clientMessageId: randomUUID(),
  });
  await until(
    "the message reaches the chat",
    () => chatState(shownAgent),
    (state) => state.userTexts.includes(text),
  );
  await replyOf(shownAgent, before);
  await until(
    "the island shows the new reply",
    island,
    (value) => value.mode === "message" && value.message.agent.id === shownAgent,
  );
});

await check("a new reply of the archived agent stays out of the island", async () => {
  const before = await chatState(archivedAgent);
  const seen: DynamicIslandPresentation[] = [];
  await send(archivedAgent, "Reply once more while you are archived.");
  await replyOf(archivedAgent, before, async () => {
    seen.push(await island());
  });
  seen.push(...(await settledIsland()));
  assertArchivedAbsent("during and after the reply", seen);
  const last = seen.at(-1);
  assert.ok(
    last?.mode === "message" && last.message.agent.id === shownAgent,
    `the island shows ${JSON.stringify(last)}`,
  );
});

await check("Open chat in the island opens the shown agent", async () => {
  const presentation = await island();
  assert.ok(presentation.mode === "message" && presentation.message.agent.id === shownAgent);
  await performIslandAction({
    type: "open-message",
    serverId: SERVER_ID,
    agentId: shownAgent,
    messageId: presentation.message.messageId,
  });
  await until("the main window opens the chat", openedChat, (name) => name === shownName);
});

await page.evaluate((key) => window.localStorage.removeItem(key), ARCHIVED_KEY);
main.close();
await browser.close().catch(() => undefined);

const modes = [
  ...new Set(islandSeen.map((presentation) => `${presentation.mode}:${islandAgentIds(presentation).join(",")}`)),
];
const report = { archivedAgent, shownAgent, checks, notes, islandModes: modes };
const path = join(OUT, "report.json");
writeFileSync(path, `${JSON.stringify(report, null, 2)}\n`);
logger.info(`report: ${path}`);
const failed = checks.filter((entry) => !entry.passed);
if (failed.length > 0) {
  logger.error(`${failed.length} of ${checks.length} checks failed.`);
  process.exit(1);
}
logger.info(`${checks.length} checks passed.`);
process.exit(0);
