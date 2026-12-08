import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { isBoolean, isDynamicRecord, isNumber } from "@codebot/contracts/runtime-values";
import { createCodeBotLogger } from "@codebot/logging";
import { type Browser, chromium, type Page } from "playwright-core";
import { InspectorClient } from "./dev-automation/inspector-client";
import { readScriptArguments } from "./script-arguments";

const USAGE = `Usage: bun scripts/main-window-hidden-reload-e2e.ts --debug-port=<port> --inspector-port=<port>

Drives a running development app that has its own profile and synthetic chats, was started with
--remote-debugging-port=<debug port> and --inspect=127.0.0.1:<inspector port>, and has
CODEBOT_DEV_HIDDEN_RELOAD_SECONDS=2 in its environment. The script changes the memory limit and the
gap in the main process, hides, minimizes and shows the main window, opens chats, a dialog and a
draft, and writes .codebot-build/main-window-hidden-reload/report.json. Do not point it at a profile
that has real chats.`;

const OUT = resolve(import.meta.dirname, "../.codebot-build/main-window-hidden-reload");
const STEP_MS = 60_000;
const QUIET_MS = 9_000;
const RELOAD_GAP_SECONDS = 15;
const RATE_GAP_SECONDS = 25;
const logger = createCodeBotLogger("main-window-hidden-reload-e2e");

declare global {
  interface Window {
    hiddenReloadAsks?: number;
    hiddenReloadTone?: AudioContext;
  }
}

interface Check {
  name: string;
  passed: boolean;
  detail?: string;
}

interface PageState {
  origin: number;
  agentName: string | null;
  composerText: string;
  rows: number;
}

interface Reload {
  label: string;
  memoryBeforeMb: number;
  memoryAfterMb: number | null;
  documentToReadyMs: number;
  newProcess: boolean;
}

const parsed = readScriptArguments({
  usage: USAGE,
  options: { "debug-port": { type: "string" }, "inspector-port": { type: "string" } },
});
if (!parsed) process.exit(0);
const debugPort = Number(parsed.values["debug-port"]);
const inspectorPort = Number(parsed.values["inspector-port"]);
assert.ok(Number.isInteger(debugPort) && Number.isInteger(inspectorPort), USAGE);

const checks: Check[] = [];
const reloads: Reload[] = [];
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
    await new Promise((next) => setTimeout(next, 100));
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
      return url.startsWith("http") && !url.includes("helper.html") && !url.includes("window=chat");
    });
  assert.ok(page, "The main window page is not open.");
  return page;
}

let page = mainPage();
const origin = new URL(page.url()).origin;
const WINDOW = `require("electron").BrowserWindow.getAllWindows().find((w) => { const u = w.webContents.getURL(); return u.startsWith(${JSON.stringify(origin)}) && !u.includes("helper.html") && !u.includes("window=chat"); })`;

async function inMain(expression: string): Promise<number | boolean | null> {
  const value = await main.evaluate(
    `(() => { const w = ${WINDOW}; if (!w) throw new Error("no main window"); return ${expression}; })()`,
  );
  return isNumber(value) || isBoolean(value) ? value : null;
}

async function pageOrigin(): Promise<number | null> {
  const value = await inMain(
    `w.webContents.isCrashed() || w.webContents.isLoading() ? null : w.webContents.executeJavaScript("performance.timeOrigin")`,
  );
  return isNumber(value) ? value : null;
}

async function reloadedOrigin(label: string, previous: number, timeoutMs = STEP_MS): Promise<number> {
  const value = await until(label, pageOrigin, (next) => next !== null && next !== previous, timeoutMs);
  assert.ok(value !== null);
  await browser.close().catch(() => undefined);
  browser = await chromium.connectOverCDP(`http://127.0.0.1:${debugPort}`);
  page = mainPage();
  return value;
}

async function rendererMemoryMb(): Promise<number> {
  return page.evaluate(() => window.codebot.hiddenReload.memoryMb());
}

async function setPolicy(limitMb: number, gapSeconds: number): Promise<void> {
  await main.evaluate(
    `Object.assign(process.env, { CODEBOT_DEV_HIDDEN_RELOAD_LIMIT_MB: "${limitMb}", CODEBOT_DEV_HIDDEN_RELOAD_GAP_SECONDS: "${gapSeconds}" })`,
  );
}

async function windowState(change: string, reached: string): Promise<void> {
  await until(
    `the main window: ${reached}`,
    async () => {
      if ((await inMain(reached)) === true) return true;
      await inMain(`(${change}, true)`);
      await new Promise((next) => setTimeout(next, 300));
      return inMain(reached);
    },
    (done) => done === true,
    10_000,
  );
}

const hide = () => windowState("w.hide()", "!w.isVisible()");
const show = () => windowState("w.isMinimized() ? w.restore() : w.showInactive()", "w.isVisible() && !w.isMinimized()");
const minimize = () => windowState("w.minimize()", "w.isMinimized()");

async function readState(): Promise<PageState> {
  return page.evaluate(() => {
    const pressed = document.querySelector('[aria-pressed="true"] .agent-row-name');
    const composer = document.querySelector('.composer-wrap [role="textbox"]');
    return {
      origin: performance.timeOrigin,
      agentName: pressed?.textContent?.trim() ?? null,
      composerText: composer?.textContent?.trim() ?? "",
      rows: document.querySelectorAll(".agent-row-name").length,
    };
  });
}

async function workspaceReady(previousOrigin: number): Promise<PageState> {
  return until(
    "the page is back",
    readState,
    (state) => state.origin !== previousOrigin && state.rows > 0 && state.agentName !== null,
  );
}

async function countAsks(): Promise<number> {
  return page.evaluate(() => {
    if (window.hiddenReloadAsks === undefined) {
      window.hiddenReloadAsks = 0;
      window.codebot.hiddenReload.onRequest(() => {
        window.hiddenReloadAsks = (window.hiddenReloadAsks ?? 0) + 1;
      });
    }
    return window.hiddenReloadAsks;
  });
}

async function openAgent(index: number): Promise<string> {
  const name = await page.evaluate((at) => {
    const rows = [...document.querySelectorAll(".agent-row-name")];
    const row = rows[at % rows.length];
    row?.closest("button")?.click();
    return row?.textContent?.trim() ?? "";
  }, index);
  await until(`chat ${name} is open`, readState, (state) => state.agentName === name);
  return name;
}

async function expectNoReload(label: string, asked: "asked" | "not asked"): Promise<void> {
  const before = await readState();
  const asksBefore = await countAsks();
  await hide();
  if (asked === "asked") {
    await until(`${label}: the main process asks twice`, countAsks, (asks) => asks >= asksBefore + 2);
  } else {
    await new Promise((next) => setTimeout(next, QUIET_MS));
    assert.equal(await countAsks(), asksBefore, `${label}: the main process asked the page`);
  }
  const after = await readState();
  assert.equal(after.origin, before.origin, `${label}: the page reloaded`);
}

async function expectReload(label: string, during?: () => Promise<void>): Promise<PageState> {
  const before = await readState();
  const memoryBeforeMb = await rendererMemoryMb();
  const processBefore = await inMain("w.webContents.getOSProcessId()");
  await countAsks();
  await hide();
  const reloaded = await reloadedOrigin(`${label}: the hidden page reloads`, before.origin);
  await during?.();
  const after = await workspaceReady(before.origin);
  const documentToReadyMs = await page.evaluate(() => Math.round(performance.now()));
  await countAsks();
  const newProcess = (await inMain("w.webContents.getOSProcessId()")) !== processBefore;
  reloads.push({
    label,
    memoryBeforeMb,
    memoryAfterMb: await rendererMemoryMb().catch(() => null),
    documentToReadyMs,
    newProcess,
  });
  assert.notEqual(reloaded, before.origin);
  assert.ok(newProcess, `${label}: the page loaded again in its old renderer process`);
  assert.equal(after.agentName, before.agentName, `${label}: the open chat changed`);
  return after;
}

async function dockSeats(): Promise<number | null> {
  const value = await main.evaluate(
    `(() => { const dock = require("electron").webContents.getAllWebContents().find((c) => c.getURL().includes("surface=agent-dock")); return dock ? dock.executeJavaScript("document.querySelectorAll('[class*=agent-dock-seat]').length") : null; })()`,
  );
  return isNumber(value) ? value : null;
}

async function islandPresentation(): Promise<string | null> {
  const value = await main.evaluate(
    `(() => { const island = require("electron").webContents.getAllWebContents().find((c) => c.getURL().includes("surface=dynamic-island")); return island ? island.executeJavaScript("window.codebot.dynamicIsland.getPresentation().then((p) => JSON.stringify(p))") : null; })()`,
  );
  return typeof value === "string" ? value : null;
}

mkdirSync(OUT, { recursive: true });
const info = await page.evaluate(() => window.codebot.getAppInfo());
const islandAvailable = isDynamicRecord(info) && info.dynamicIslandUnavailable !== true;

await setPolicy(1_000_000, 1);
await show();
await until(
  "the workspace is shown",
  async () => {
    const languageStep = page.locator(".language-wheel-continue");
    if (await languageStep.isVisible()) await languageStep.click();
    return readState();
  },
  (state) => state.rows > 1 && state.agentName !== null,
);
const firstAgent = await openAgent(1);

await check("a small page is asked but not reloaded", async () => {
  await expectNoReload("small", "asked");
});

await setPolicy(1, RELOAD_GAP_SECONDS);

await check("a visible page is not reloaded", async () => {
  await show();
  const before = await readState();
  const asks = await countAsks();
  await new Promise((next) => setTimeout(next, QUIET_MS));
  assert.equal(await countAsks(), asks, "the main process asked a visible page");
  assert.equal((await readState()).origin, before.origin, "a visible page reloaded");
});

await check("a big hidden page is reloaded and the open chat comes back", async () => {
  await show();
  const after = await expectReload("hidden");
  assert.equal(after.agentName, firstAgent);
});

await check("a minimized page is reloaded", async () => {
  await show();
  const before = await readState();
  await minimize();
  await reloadedOrigin("the minimized page reloads", before.origin);
  await workspaceReady(before.origin);
  await show();
});

await check("a page that plays sound is not reloaded", async () => {
  await show();
  await inMain("(w.webContents.setAudioMuted(true), true)");
  await page.evaluate(() => {
    const context = new AudioContext();
    const tone = context.createOscillator();
    const level = context.createGain();
    level.gain.value = 0.05;
    tone.connect(level).connect(context.destination);
    tone.start();
    window.hiddenReloadTone = context;
  });
  await until(
    "the page is audible",
    () => inMain("w.webContents.isCurrentlyAudible()"),
    (value) => value === true,
  );
  await expectNoReload("sound", "not asked");
  await page.evaluate(() => window.hiddenReloadTone?.close());
  await expectReload("sound stopped");
  await inMain("(w.webContents.setAudioMuted(false), true)");
});

await check("a page with an open dialog is not reloaded", async () => {
  await show();
  await page.locator(".sidebar-search-trigger").first().click();
  await until(
    "a dialog is open",
    () => page.evaluate(() => document.querySelectorAll('[role="dialog"]').length),
    (count) => count > 0,
  );
  await expectNoReload("dialog", "asked");
  await show();
  await until(
    "the dialog is closed",
    async () => {
      const open = await page.evaluate(() => document.querySelectorAll('[role="dialog"]').length);
      if (open === 0) return open;
      await page.locator('[role="dialog"] [role="combobox"]').first().press("Escape", { timeout: 2_000 });
      await new Promise((next) => setTimeout(next, 300));
      return page.evaluate(() => document.querySelectorAll('[role="dialog"]').length);
    },
    (count) => count === 0,
  );
  await expectReload("dialog closed");
});

await check("a draft with a file is not reloaded", async () => {
  await show();
  const file = join(OUT, "draft-file.txt");
  writeFileSync(file, "hidden reload e2e\n");
  const input = page.locator('.composer-wrap input[type="file"]').first();
  await input.setInputFiles(file);
  await until(
    "the file is in the draft",
    () => page.evaluate(() => document.querySelectorAll(".composer-wrap [class*=attachment]").length),
    (count) => count > 0,
  );
  await expectNoReload("draft file", "asked");
  await show();
  await page.evaluate(() => {
    for (const button of document.querySelectorAll<HTMLButtonElement>(".composer-wrap [class*=attachment] button"))
      button.click();
  });
  await until(
    "the file left the draft",
    () => page.evaluate(() => document.querySelectorAll(".composer-wrap [class*=attachment]").length),
    (count) => count === 0,
  );
});

await check("a text draft is saved and comes back after the reload", async () => {
  await show();
  const text = `hidden reload draft ${Date.now()}`;
  const composer = page.locator('.composer-wrap [role="textbox"]').first();
  if ((await composer.getAttribute("aria-disabled")) === "true") {
    notes.push("The composer is turned off because no agent program is set up; the text draft check did not run.");
    return;
  }
  await composer.click();
  await page.keyboard.insertText(text);
  await until("the draft shows", readState, (state) => state.composerText.includes(text));
  const after = await expectReload("text draft");
  assert.ok(after.composerText.includes(text), `the draft is lost: ${JSON.stringify(after.composerText)}`);
  await composer.click();
  await page.keyboard.press("Meta+A");
  await page.keyboard.press("Backspace");
});

await check("another open chat comes back after the reload", async () => {
  await show();
  const name = await openAgent(3);
  const after = await expectReload("other chat");
  assert.equal(after.agentName, name);
});

await check("the agent dock keeps its seats while the page reloads", async () => {
  await show();
  await page.evaluate(() => {
    const key = "codebot:agent-dock-preference";
    const current = JSON.parse(window.localStorage.getItem(key) ?? "{}");
    window.localStorage.setItem(key, JSON.stringify({ ...current, shown: true, placement: "screen" }));
  });
  await setPolicy(1_000_000, 1);
  const before = (await readState()).origin;
  await page.reload();
  await workspaceReady(before);
  await countAsks();
  const seats = await until("the dock shows seats", dockSeats, (count) => count !== null && count > 0);
  await setPolicy(1, RELOAD_GAP_SECONDS);
  const island = await islandPresentation();
  const seen: (number | null)[] = [];
  const islandSeen: (string | null)[] = [];
  let sampling = true;
  const sampler = (async () => {
    while (sampling) {
      seen.push(await dockSeats().catch(() => null));
      if (island !== null) islandSeen.push(await islandPresentation().catch(() => null));
      await new Promise((next) => setTimeout(next, 50));
    }
  })();
  await expectReload("dock", async () => {
    await until("the dock shows seats again", dockSeats, (count) => count === seats);
  });
  sampling = false;
  await sampler;
  notes.push(`dock seats sampled during the reload: ${JSON.stringify([...new Set(seen)])}`);
  assert.ok(
    seen.every((count) => count === seats),
    `the dock changed while the page reloaded: ${JSON.stringify(seen)}`,
  );
  if (island === null) notes.push("No Dynamic Island window is open; the island was not sampled.");
  else {
    notes.push(`island presentations sampled during the reload: ${JSON.stringify([...new Set(islandSeen)])}`);
    assert.ok(
      islandSeen.every((value) => value === island),
      `the island changed while the page reloaded: ${JSON.stringify([...new Set(islandSeen)])}`,
    );
  }
  await page.evaluate(() => {
    const key = "codebot:agent-dock-preference";
    const current = JSON.parse(window.localStorage.getItem(key) ?? "{}");
    window.localStorage.setItem(key, JSON.stringify({ ...current, shown: false }));
  });
});

await check("the page is not reloaded again before the gap ends", async () => {
  await show();
  await setPolicy(1, RATE_GAP_SECONDS);
  const before = await readState();
  const loadedAt = Date.now() - (await page.evaluate(() => performance.now()));
  await hide();
  const reloadedAt = await reloadedOrigin(
    "the page reloads after the gap",
    before.origin,
    (RATE_GAP_SECONDS + 30) * 1000,
  );
  const gapSeconds = (reloadedAt - loadedAt) / 1000;
  notes.push(`seconds between two hidden reloads with a ${RATE_GAP_SECONDS} s gap: ${gapSeconds.toFixed(1)}`);
  assert.ok(gapSeconds >= RATE_GAP_SECONDS, `the page reloaded after ${gapSeconds} s`);
  await workspaceReady(before.origin);
  await show();
  await setPolicy(1_000_000, 1);
});

if (!islandAvailable) notes.push("The Dynamic Island is not available on this computer; its check did not run.");

await show();
await setPolicy(1_000_000, 1);
main.close();

const report = { checks, reloads, notes };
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
