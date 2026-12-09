import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { dirname, join } from "node:path";
import { redactText } from "@codebot/logging";
import { app, BrowserWindow } from "electron";
import { BrowserHost } from "../src/backend/browser-host";
import { runCauseEffect } from "../src/backend/effect-boundary";
import type { DynamicToolCallParams } from "../src/backend/protocol";

const argument = (name: string) => {
  const value = process.argv.find((item) => item.startsWith(`--${name}=`))?.slice(name.length + 3);
  if (!value) throw new Error(`Missing ${name}.`);
  return value;
};
const fixtureRoot = argument("fixture-root");
const reportPath = argument("report-path");
const runId = argument("run-id");

const STATE_DEADLINE_MS = 20_000;
const IDLE_CLOSE_MS = 1_500;
const VIEW_BOUNDS = { x: 0, y: 0, width: 800, height: 600 };
const THREAD = "fixture-thread";
const AGENT = "fixture-agent";
const SIDE_THREAD = "side-thread";
const CHANNEL_THREAD = "channel-thread";

const PAGE = `<!doctype html><meta charset="utf-8"><title>Fixture</title>
<button id="first" onclick="window.open('/first', 'first', 'width=300,height=300')">First</button>
<button id="second" onclick="window.open('/second', 'second', 'width=300,height=300')">Second</button>`;

const cases: string[] = [];
const server = createServer((_request, response) => {
  response.setHeader("Content-Type", "text/html; charset=utf-8");
  response.end(PAGE);
});

let browser: BrowserHost | undefined;
let window: BrowserWindow | undefined;
let sequence = 0;
let closeIdleTabs = false;
let agentTabLimit = 1;
let runningThread: string | null = null;

void main().catch((error) => {
  process.stderr.write(`${redactText(String(error))}\n`);
  app.exit(1);
});

async function main(): Promise<void> {
  app.setPath("userData", join(fixtureRoot, "profile"));
  app.setPath("sessionData", join(fixtureRoot, "session"));
  if (process.platform === "darwin") app.setActivationPolicy("accessory");
  try {
    await new Promise<void>((resolve, reject) => {
      server.once("error", reject);
      server.listen(0, "127.0.0.1", resolve);
    });
    const address = server.address();
    assert(address && typeof address === "object", "Fixture server address missing.");
    const url = `http://127.0.0.1:${address.port}/page`;
    await app.whenReady();
    window = new BrowserWindow({
      show: false,
      width: 1024,
      height: 768,
      focusable: false,
      webPreferences: { sandbox: true, contextIsolation: true, nodeIntegration: false },
    });
    const statePath = join(fixtureRoot, "tabs.json");
    const options = {
      agentTabLimit: () => agentTabLimit,
      closeIdleTabs: () => closeIdleTabs,
      turnRunning: (threadId: string) => threadId === runningThread,
      agentChat: (threadId: string) =>
        threadId === CHANNEL_THREAD ? null : { agentId: AGENT, sideThread: { taskId: threadId, title: threadId } },
      tabSleep: { sweepMs: 100, awakeGraceMs: 10 * 60_000 },
      tabClose: { sweepMs: 200, idleMs: IDLE_CLOSE_MS },
    };
    const host = new BrowserHost(window, join(fixtureRoot, "downloads"), statePath, options);
    browser = host;

    const first = await openTab(host, url);
    await refused(host, "open", { url }, /limit is 1.*Use navigate in an open tab/s);
    cases.push("second-tab-refused");
    await refused(host, "open", { url }, /limit is 1/, SIDE_THREAD);
    cases.push("limit-is-shared-by-the-chats-of-the-agent");
    await refused(host, "open", { url }, /Another chat of this agent uses the tab/, CHANNEL_THREAD);
    cases.push("chat-without-access-is-told-to-wait");
    await openTab(host, url, THREAD, "other-agent");
    cases.push("other-agent-has-its-own-limit");
    const person = await runCauseEffect(host.open(url, THREAD, AGENT));
    cases.push("person-tab-is-not-limited");

    await call(host, "click", { tabId: first, target: { kind: "css", selector: "#first" } });
    await until(() => agentTabs(host).length === 3, "The sign-in popup did not open.");
    await call(host, "click", { tabId: first, target: { kind: "css", selector: "#second" } });
    await until(
      () => host.listTabs().find((tab) => tab.id === first)?.popupFailure !== undefined,
      "The second popup was not refused.",
    );
    cases.push("one-popup-opens-and-the-second-is-refused");

    const popup = agentTabs(host).find((id) => id !== first && id !== person.id);
    assert(popup, "The popup tab is missing.");
    await call(host, "close_tab", { tabId: popup });
    await call(host, "close_tab", { tabId: first });
    const [left, right] = await Promise.allSettled([call(host, "open", { url }), call(host, "open", { url })]);
    assert.equal(agentTabs(host).length, 2, `Two opens at once passed the limit: ${left.status}, ${right.status}.`);
    cases.push("close-frees-the-slot-and-two-opens-at-once-keep-the-limit");

    agentTabLimit = 2;
    await openTab(host, url);
    agentTabLimit = 1;
    cases.push("a-higher-limit-permits-another-tab");

    runningThread = THREAD;
    closeIdleTabs = true;
    const idle = agentTabs(host).filter((id) => id !== person.id);
    await new Promise<void>((resolve) => setTimeout(resolve, IDLE_CLOSE_MS * 2));
    assert(
      idle.every((id) => agentTabs(host).includes(id)),
      "A tab of a running turn was closed too early.",
    );
    cases.push("running-turn-keeps-its-tab");

    const shown = idle.at(-1);
    assert(shown, "The shown tab is missing.");
    await runCauseEffect(host.activate(shown));
    await runCauseEffect(host.setVisible({ visible: true, bounds: VIEW_BOUNDS }));
    runningThread = null;
    await until(() => agentTabs(host).filter((id) => id !== person.id).length === 1, "The idle tab was not closed.");
    assert(agentTabs(host).includes(shown), "The shown tab was closed.");
    cases.push("shown-tab-stays-open");
    await runCauseEffect(host.setVisible({ visible: false }));
    await until(() => !agentTabs(host).includes(shown), "The hidden idle tab was not closed.");
    assert(agentTabs(host).includes(person.id), "The tab that a person opened was closed.");
    cases.push("idle-agent-tab-closes-and-person-tab-stays");
    await refused(host, "snapshot", { tabId: shown }, /it was idle, so CodeBot closed it/);
    cases.push("agent-gets-the-reason");

    closeIdleTabs = false;
    await openTab(host, url);
    await runCauseEffect(host.destroy());
    const restored = new BrowserHost(window, join(fixtureRoot, "downloads"), statePath, options);
    browser = restored;
    await runCauseEffect(restored.restore([{ id: AGENT, threadId: THREAD }]));
    await refused(restored, "open", { url }, /limit is 1/);
    cases.push("limit-counts-restored-tabs");

    await report({ status: "passed", electron: process.versions.electron, platform: process.platform });
  } catch (error) {
    await report({ status: "failed", reason: redactText(String(error)) });
    process.exitCode = 1;
  } finally {
    if (browser) await runCauseEffect(browser.destroy());
    if (window && !window.isDestroyed()) window.destroy();
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
    app.exit(Number(process.exitCode ?? 0));
  }
}

function params(
  tool: string,
  args: DynamicToolCallParams["arguments"],
  threadId: string,
  ownerAgentId: string,
): DynamicToolCallParams {
  return {
    namespace: "codebot_browser",
    tool,
    arguments: args,
    ownerAgentId,
    threadId,
    turnId: "fixture-turn",
    callId: `tab-limits-${++sequence}`,
  };
}

async function call(
  host: BrowserHost,
  tool: string,
  args: DynamicToolCallParams["arguments"],
  threadId = THREAD,
  agentId = AGENT,
): Promise<string> {
  const result = await runCauseEffect(host.handleDynamicTool(params(tool, args, threadId, agentId)));
  const text = result.contentItems.flatMap((item) => (item.type === "inputText" ? [item.text] : [])).join("\n");
  if (!result.success) throw new Error(text);
  return text;
}

async function openTab(host: BrowserHost, url: string, threadId = THREAD, agentId = AGENT): Promise<string> {
  const before = new Set(host.listTabs().map((tab) => tab.id));
  await call(host, "open", { url }, threadId, agentId);
  const opened = host.listTabs().find((tab) => !before.has(tab.id));
  assert(opened, "The tab did not open.");
  return opened.id;
}

async function refused(
  host: BrowserHost,
  tool: string,
  args: DynamicToolCallParams["arguments"],
  message: RegExp,
  threadId = THREAD,
): Promise<void> {
  await assert.rejects(call(host, tool, args, threadId), message);
}

function agentTabs(host: BrowserHost): string[] {
  return host
    .listTabs()
    .filter((tab) => tab.ownerAgentId === AGENT)
    .map((tab) => tab.id);
}

async function until(state: () => boolean, message: string): Promise<void> {
  const deadline = Date.now() + STATE_DEADLINE_MS;
  while (!state()) {
    if (Date.now() >= deadline) throw new Error(message);
    await new Promise<void>((resolve) => setTimeout(resolve, 50));
  }
}

async function report(result: Record<string, string | undefined>): Promise<void> {
  await mkdir(dirname(reportPath), { recursive: true });
  await writeFile(
    reportPath,
    `${JSON.stringify({ runId, sourceSha: argument("source-sha"), cases, ...result }, null, 2)}\n`,
  );
}
