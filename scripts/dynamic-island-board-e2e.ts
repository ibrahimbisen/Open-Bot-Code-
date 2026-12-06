import assert from "node:assert/strict";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import type { DynamicIslandBoard, DynamicIslandPresentation, UpdateAgentInput } from "@codebot/contracts/ipc";
import { createCodeBotLogger } from "@codebot/logging";
import { type Browser, chromium, type Page } from "playwright-core";
import { InspectorClient } from "./dev-automation/inspector-client";
import { readScriptArguments } from "./script-arguments";

const USAGE = `Usage: bun scripts/dynamic-island-board-e2e.ts --debug-port=<port> --inspector-port=<port> --codex-log=<path>

Drives a running development app that has its own profile, was started with
--remote-debugging-port=<debug port> and --inspect=127.0.0.1:<inspector port>, and uses a fake Codex CLI
(scripts/dev-automation/bench-fake-codex.ts) that writes its log to <path>. The profile must have at
least 7 agents. The script turns the Dynamic Island on when it is off. The script makes one agent reply, makes 4
agents work, makes one agent ask a question and one agent ask for an approval. It then uses the agent
list of the island: it approves, answers, opens a chat. Last, one agent ends its turn while two of its
subagents still run, and the script checks that the agent stays under Working until they end. It writes
.codebot-build/dynamic-island-board/report.json and screenshots. Do not point it at a profile that has
real chats.`;

const OUT = resolve(import.meta.dirname, "../.codebot-build/dynamic-island-board");
const STEP_MS = 90_000;
const SAMPLE_MS = 200;
const WORKERS = 4;
const SERVER_ID = "local";
const TIME_LABEL = /^(now|\d+m ago|\d{1,2}:\d{2}(\s?[AP]M)?|[A-Z][a-z]{2} \d{1,2})$/u;
const ELAPSED_LABEL = /^(<1m|\d+m|\d+h \d+m)$/u;
const logger = createCodeBotLogger("dynamic-island-board-e2e");

interface Check {
  name: string;
  passed: boolean;
  detail?: string;
}

interface BoardDom {
  state: string | null;
  focus: string | null;
  needsYou: { name: string; open: boolean; time: string; datetime: string | null }[];
  working: { name: string; time: string; datetime: string | null; task: string; subagents: string }[];
  replies: { name: string; time: string; datetime: string | null }[];
  buttons: string[];
  options: string[];
}

const parsed = readScriptArguments({
  usage: USAGE,
  options: {
    "debug-port": { type: "string" },
    "inspector-port": { type: "string" },
    "codex-log": { type: "string" },
  },
});
if (!parsed) process.exit(0);
const debugPort = Number(parsed.values["debug-port"]);
const inspectorPort = Number(parsed.values["inspector-port"]);
const codexLog = parsed.values["codex-log"] ?? "";
assert.ok(Number.isInteger(debugPort) && Number.isInteger(inspectorPort) && codexLog.length > 0, USAGE);

const checks: Check[] = [];
const notes: string[] = [];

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
const browser: Browser = await chromium.connectOverCDP(`http://127.0.0.1:${debugPort}`);
const pages = () => browser.contexts().flatMap((context) => context.pages());

function mainPage(): Page {
  const page = pages().find((candidate) => {
    const url = candidate.url();
    const app = url.startsWith("codebot-app://app/") || /^http:\/\/(127\.0\.0\.1|localhost):/.test(url);
    return app && !url.includes("helper.html") && !url.includes("window=") && !url.includes("surface=");
  });
  assert.ok(page, "The main window page is not open.");
  return page;
}

const page = mainPage();
const origin = page.url().match(/^[a-z-]+:\/\/[^/]+/)?.[0] ?? page.url();
const WINDOW = `require("electron").BrowserWindow.getAllWindows().find((w) => { const u = w.webContents.getURL(); return u.startsWith(${JSON.stringify(origin)}) && !u.includes("helper.html") && !u.includes("window=") && !u.includes("surface="); })`;

async function inMain(statement: string): Promise<void> {
  await main.evaluate(`(() => { const w = ${WINDOW}; if (!w) throw new Error("no main window"); ${statement}; })()`);
}

if (!pages().some((candidate) => candidate.url().includes("surface=dynamic-island"))) {
  await page.evaluate(async () => {
    const preference = await window.codebot.dynamicIsland.getPreference();
    await window.codebot.dynamicIsland.setPreference({ ...preference, enabled: true });
  });
}
const islandPage = await until(
  "the Dynamic Island page is open",
  async () => pages().find((candidate) => candidate.url().includes("surface=dynamic-island")) ?? null,
  (found) => found !== null,
  30_000,
);
assert.ok(islandPage, "No Dynamic Island window is open. Turn on the island in Settings.");
const islandWindow: Page = islandPage;

async function presentation(): Promise<DynamicIslandPresentation> {
  return islandWindow.evaluate(() => window.codebot.dynamicIsland.getPresentation());
}

async function board(): Promise<DynamicIslandBoard> {
  const value = await presentation();
  assert.ok(value.mode !== "idle" || value.board, "The presentation has no agent list.");
  assert.ok(value.board, `The presentation has no agent list: ${JSON.stringify(value).slice(0, 300)}`);
  return value.board;
}

async function boardDom(): Promise<BoardDom> {
  return islandWindow.evaluate(() => {
    const text = (node: Element | null | undefined) => node?.textContent?.trim() ?? "";
    const rows = (selector: string) => [...document.querySelectorAll(selector)];
    return {
      state: document.querySelector(".dynamic-island")?.getAttribute("data-state") ?? null,
      focus: document.querySelector(".island-board")?.getAttribute("data-focus") ?? null,
      needsYou: rows(".island-board-attention").map((row) => ({
        name: text(row.querySelector(".island-board-name")),
        open: row.getAttribute("data-open") === "true",
        time: text(row.querySelector(".island-board-time")),
        datetime: row.querySelector(".island-board-time")?.getAttribute("datetime") ?? null,
      })),
      working: rows(".island-board-working").map((row) => ({
        name: text(row.querySelector(".island-board-name")),
        time: text(row.querySelector(".island-board-time")),
        datetime: row.querySelector(".island-board-time")?.getAttribute("datetime") ?? null,
        task: text(row.querySelector(".island-board-text")),
        subagents: text(row.querySelector("[data-kind='subagents']")),
      })),
      replies: rows(".island-board-reply").map((row) => ({
        name: text(row.querySelector(".island-board-name")),
        time: text(row.querySelector(".island-board-time")),
        datetime: row.querySelector(".island-board-time")?.getAttribute("datetime") ?? null,
      })),
      buttons: rows(".island-board button").map((button) => text(button)),
      options: rows(".island-board-option").map((button) => text(button)),
    };
  });
}

async function shot(name: string): Promise<void> {
  await islandWindow.screenshot({ path: join(OUT, `${name}.png`), omitBackground: true }).catch((error) => {
    notes.push(`screenshot ${name} failed: ${error instanceof Error ? error.message : String(error)}`);
  });
}

async function hoverIsland(): Promise<void> {
  const box = await islandWindow.locator(".dynamic-island").first().boundingBox();
  assert.ok(box, "The island has no box.");
  if ((await boardDom()).state !== "expanded") await islandWindow.mouse.move(1, 1);
  await islandWindow.mouse.move(box.x + box.width / 2, box.y + Math.min(12, box.height / 2));
  await until("the island opens on hover", boardDom, (dom) => dom.state === "expanded", 10_000);
}

async function showAll(): Promise<void> {
  const button = islandWindow.locator(".island-board-show-all");
  if ((await button.count()) > 0) await button.first().click({ timeout: 10_000 });
}

interface CodexEvent {
  kind?: string;
  serverRequest?: string;
  serverResponse?: string;
  result?: unknown;
  turnId?: string;
  turnEnded?: string;
  subagentsStarted?: string[];
  subagentsEnded?: string[];
  at?: number;
}

function codexEvents(): CodexEvent[] {
  return readFileSync(codexLog, "utf8")
    .split("\n")
    .filter((line) => line.trim().length > 0)
    .map((line): CodexEvent => JSON.parse(line));
}

function responseTo(kind: "approval" | "question"): string | undefined {
  const events = codexEvents();
  const request = events.findLast((event) => event.kind === kind && event.serverRequest !== undefined);
  if (!request) return undefined;
  const response = events.find((event) => event.serverResponse === request.serverRequest);
  return response ? JSON.stringify(response.result ?? null) : undefined;
}

async function openedChat(): Promise<string | null> {
  return page.evaluate(
    () => document.querySelector('[aria-pressed="true"] .agent-row-name')?.textContent?.trim() ?? null,
  );
}

async function openChat(name: string): Promise<void> {
  await until(
    `the sidebar lists ${name}`,
    () => page.evaluate(() => [...document.querySelectorAll(".agent-row-name")].map((row) => row.textContent?.trim())),
    (names) => names.includes(name),
  );
  await page.evaluate((wanted) => {
    const row = [...document.querySelectorAll(".agent-row-name")].find((entry) => entry.textContent?.trim() === wanted);
    row?.closest("button")?.click();
  }, name);
  await until(`chat ${name} is open`, openedChat, (opened) => opened === name);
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

async function clickInIsland(label: string, selector: string, name: string | RegExp): Promise<void> {
  const target = islandWindow.locator(selector).filter({ hasText: name }).first();
  await target.waitFor({ state: "visible", timeout: 10_000 }).catch(() => {
    throw new Error(`${label}: no visible ${selector} with ${String(name)}`);
  });
  await target.click({ timeout: 10_000 });
}

mkdirSync(OUT, { recursive: true });
const agents = await until(
  "the workspace lists agents",
  () => page.evaluate(() => window.codebot.agent.listAgents()),
  (listed) => listed.length >= WORKERS + 3,
);
const parked = agents.at(-1);
assert.ok(parked);
await openChat(parked.name);
const [replier, asker, approver, ...rest] = agents.filter((agent) => agent.id !== parked.id);
assert.ok(replier && asker && approver);
const workers = rest.slice(0, WORKERS);
const nameOf = new Map(agents.map((agent) => [agent.id, agent.name]));
notes.push(`agents: ${[replier, asker, approver, ...workers].map((agent) => agent.name).join(", ")}`);
await useFakeCodex([replier.id, asker.id, approver.id, ...workers.map((agent) => agent.id)]);
await page.evaluate(
  (agentId) => window.codebot.agent.updateAgentAdminSettings({ agentId, autoApprove: false }).then(() => null),
  approver.id,
);
await inMain("w.hide()");

let replyCreatedAt = "";
await check("a finished agent shows under New replies with its real time", async () => {
  await send(replier.id, "Reply once. [short]");
  const listed = await until(
    "the island lists the reply and the finished agent",
    board,
    (value) =>
      value.replies.some((reply) => reply.agent.id === replier.id) &&
      value.finished.some((item) => item.agent.id === replier.id),
  );
  const reply = listed.replies.find((entry) => entry.agent.id === replier.id);
  assert.ok(reply);
  replyCreatedAt = reply.createdAt;
  assert.ok(Math.abs(Date.parse(reply.createdAt) - Date.now()) < 120_000, `createdAt ${reply.createdAt}`);
});

await check(`all ${WORKERS} working agents are in the list, more than the 3 of the old panel`, async () => {
  for (const agent of workers) await send(agent.id, `Work on task ${agent.name}.`);
  const listed = await until("the island lists all working agents", board, (value) =>
    workers.every((agent) => value.working.some((item) => item.agent.id === agent.id)),
  );
  assert.ok(listed.working.length >= WORKERS, `working ${listed.working.length}`);
  for (const item of listed.working) {
    assert.ok(item.startedAt && Date.parse(item.startedAt) <= Date.now(), `startedAt ${item.startedAt}`);
  }
  const value = await presentation();
  assert.ok(value.mode === "working" && value.working.length <= 3, `mode ${value.mode}`);
});

await check("the hover list shows every working agent with its elapsed time and the reply time", async () => {
  await hoverIsland();
  const dom = await until(
    "the list shows the working agents",
    boardDom,
    (value) => value.working.length >= WORKERS && value.replies.length > 0,
    10_000,
  );
  await shot("working-hover");
  for (const agent of workers) {
    assert.ok(
      dom.working.some((row) => row.name === agent.name),
      `${agent.name} is not in ${JSON.stringify(dom.working)}`,
    );
  }
  for (const row of dom.working) assert.match(row.time, ELAPSED_LABEL, `elapsed of ${row.name}`);
  for (const agent of workers) {
    assert.ok(!dom.replies.some((row) => row.name === agent.name), `${agent.name} is also under New replies`);
  }
  const reply = dom.replies.find((row) => row.name === replier.name);
  assert.ok(reply, `no reply row in ${JSON.stringify(dom.replies)}`);
  assert.equal(reply.datetime, replyCreatedAt);
  assert.match(reply.time, TIME_LABEL);
  await islandWindow.mouse.move(2, 370);
  await until("the island closes", boardDom, (value) => value.state === "compact", 10_000);
});

await check("a question and an approval open the island by themselves with the newest request open", async () => {
  await send(asker.id, "Ask me one question. [question]");
  await until("the question is listed", board, (value) => value.attention.some((entry) => entry.mode === "question"));
  await send(approver.id, "Ask for an approval. [approval]");
  const listed = await until("both requests are listed", board, (value) => value.attention.length >= 2);
  assert.equal(listed.attention[0]?.mode, "approval", "the newest request is not first");
  assert.ok(
    listed.attention.every((entry) => entry.since && Date.parse(entry.since) <= Date.now()),
    "a request has no time",
  );
  assert.ok(
    !listed.working.some((item) => item.agent.id === asker.id || item.agent.id === approver.id),
    "an agent that waits for an answer is also under Working",
  );
  const value = await presentation();
  assert.ok(value.mode === "question" || value.mode === "approval", `the mode for the phone is ${value.mode}`);
  const dom = await until(
    "the island opens with the requests",
    boardDom,
    (state) => state.state === "expanded" && state.needsYou.length >= 2,
    10_000,
  );
  await shot("needs-you-popped");
  assert.equal(dom.focus, "urgent");
  assert.equal(dom.needsYou[0]?.name, approver.name);
  assert.ok(dom.needsYou[0]?.open, "the newest request is not open");
  assert.ok(!dom.needsYou[1]?.open, "the older request is also open");
  for (const row of dom.needsYou) assert.match(row.time, TIME_LABEL, `time of ${row.name}`);
  assert.ok(
    dom.buttons.some((label) => /^Show all: \d+ working/u.test(label)),
    `no Show all button in ${JSON.stringify(dom.buttons)}`,
  );
  assert.equal(dom.working.length, 0, "the urgent view shows the working list");
});

await check("Approve in the list answers the approval and opens the question", async () => {
  await hoverIsland();
  await clickInIsland("approve", ".island-board-attention[data-open='true'] button", /^Approve$/u);
  const response = await until("the fake Codex gets the decision", async () => responseTo("approval"), Boolean);
  assert.ok(response?.includes('"decision":"accept"'), `decision ${response}`);
  const dom = await until(
    "the question opens",
    boardDom,
    (state) => state.needsYou.length === 1 && state.needsYou[0]?.open === true && state.options.length > 0,
    15_000,
  );
  await shot("question-next");
  assert.equal(dom.needsYou[0]?.name, asker.name);
  assert.equal(dom.state, "expanded", "the island closed after the answer");
});

await check("an option in the list answers the question", async () => {
  await clickInIsland("answer", ".island-board-option", "Official data");
  const response = await until("the fake Codex gets the answer", async () => responseTo("question"), Boolean);
  assert.ok(response?.includes("Official data"), `answer ${response}`);
  await until("the request leaves the list", board, (value) => value.attention.length === 0);
  await shot("after-answers");
});

await check("a working agent row opens its chat", async () => {
  await hoverIsland();
  await showAll();
  const target = workers[0];
  assert.ok(target);
  await clickInIsland("open chat", ".island-board-working .island-board-row", target.name);
  await until("the main window opens the chat", openedChat, (name) => name === target.name);
  await inMain("w.hide()");
});

await check("Open chat of a reply opens the chat", async () => {
  await hoverIsland();
  await showAll();
  const row = islandWindow.locator(".island-board-reply").filter({ hasText: replier.name }).first();
  const moreReplies = islandWindow.locator(".island-board-more-replies");
  if ((await row.count()) === 0 && (await moreReplies.count()) > 0)
    await moreReplies.first().click({ timeout: 10_000 });
  if ((await row.getAttribute("data-open")) !== "true") await row.locator(".island-board-row").click();
  await shot("reply-open");
  await row.getByRole("button", { name: "Open chat" }).click({ timeout: 10_000 });
  await until("the main window opens the chat", openedChat, (name) => name === nameOf.get(replier.id));
});

await check("an agent with an ended turn and running subagents stays under Working until they end", async () => {
  const helper = workers.at(-1);
  assert.ok(helper);
  await inMain("w.hide()");
  const before = codexEvents().length;
  const newEvents = () => codexEvents().slice(before);
  await send(helper.id, "Start two helpers in the background. [subagents] [short]");
  const started = await until(
    "the fake Codex starts the subagents",
    async () => newEvents().find((event) => event.subagentsStarted !== undefined),
    Boolean,
  );
  assert.ok(started?.turnId && started.at);
  const parentTurn = started.turnId;
  const ended = await until(
    "the turn of the agent ends",
    async () => newEvents().find((event) => event.turnEnded === parentTurn),
    Boolean,
  );
  const listed = await until("the island lists the agent under Working with its subagents", board, (value) =>
    value.working.some((item) => item.agent.id === helper.id && item.turnId === null && item.subagents === 2),
  );
  assert.ok(!newEvents().some((event) => event.subagentsEnded !== undefined), "the subagents ended before the check");
  const item = listed.working.find((entry) => entry.agent.id === helper.id);
  assert.ok(item?.startedAt);
  assert.equal(item.task, "2 subagents running");
  const startedAt = Date.parse(item.startedAt);
  assert.ok(Math.abs(startedAt - (started.at ?? 0)) < 5_000, `startedAt ${item.startedAt}, spawn ${started.at}`);
  assert.ok(startedAt <= (ended?.at ?? 0), `startedAt ${item.startedAt} is after the turn end ${ended?.at}`);
  assert.ok(!listed.replies.some((reply) => reply.agent.id === helper.id), "the agent is also under New replies");
  assert.ok(!listed.finished.some((entry) => entry.agent.id === helper.id), "the agent is also under Finished");
  const value = await presentation();
  assert.ok(
    value.mode === "working" && value.working.some((entry) => entry.agent.id === helper.id),
    `the compact island does not show the agent as working: ${value.mode}`,
  );
  await hoverIsland();
  await showAll();
  const dom = await until(
    "the list shows the agent with its subagents",
    boardDom,
    (state) => state.working.some((row) => row.name === helper.name && row.subagents === "2"),
    10_000,
  );
  await shot("subagents-working");
  const row = dom.working.find((entry) => entry.name === helper.name);
  assert.ok(row);
  assert.equal(row.task, "2 subagents running");
  assert.equal(row.datetime, item.startedAt);
  assert.match(row.time, ELAPSED_LABEL);
  await islandWindow.mouse.move(2, 370);
  await until(
    "the subagents end",
    async () => newEvents().some((event) => event.subagentsEnded !== undefined),
    Boolean,
  );
  const after = await until(
    "the agent leaves Working",
    board,
    (state) =>
      !state.working.some((entry) => entry.agent.id === helper.id) &&
      state.finished.some((entry) => entry.agent.id === helper.id),
  );
  notes.push(`after the subagents: replies ${after.replies.map((reply) => nameOf.get(reply.agent.id)).join(", ")}`);
  await shot("subagents-ended");
});

main.close();
await browser.close().catch(() => undefined);

const report = { serverId: SERVER_ID, checks, notes };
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
