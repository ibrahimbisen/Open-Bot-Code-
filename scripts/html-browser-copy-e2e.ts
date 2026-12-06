import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { CHAT_HTML_PREVIEW_POLICY } from "@codebot/contracts/chat-preview";
import { INPUT_LIMITS } from "@codebot/contracts/input-limits";
import { isString } from "@codebot/contracts/runtime-values";
import { chromium, type Page } from "playwright-core";
import { createChecks, until } from "./app-e2e-support";
import { InspectorClient } from "./dev-automation/inspector-client";
import { readScriptArguments } from "./script-arguments";

const USAGE = `Usage: bun scripts/html-browser-copy-e2e.ts --debug-port=<port> --inspector-port=<port>
  [--agent=<name>] [--browser-executable=<path>]

Drives a running development app with the seeded showcase profile (bun run dev:seed), started with
--remote-debugging-port=<debug port> and --inspect=127.0.0.1:<inspector port>. The script replaces
shell.openExternal in the main process with a recorder, so no browser opens. It opens the chat of
the agent (default "Chief"), clicks "Open in browser" on the HTML preview card and in its expanded
view, and checks the written files, their Content-Security-Policy, the removal of old copies and
the input limits. With --browser-executable, a headless Chromium also opens a copy with a script,
an image and a style sheet from the network, and the script must not run and nothing may load. It writes .codebot-build/html-browser-copy/report.json and card.png.`;

const OUT = resolve(import.meta.dirname, "../.codebot-build/html-browser-copy");
const RECORDER = "__htmlBrowserCopyE2e";
const SEED_MARKUP = '<strong style="font-size:18px">Launch status</strong>';
const BUTTON = "Open in browser";
const DAY_MS = 24 * 60 * 60 * 1000;

const parsed = readScriptArguments({
  usage: USAGE,
  options: {
    "debug-port": { type: "string" },
    "inspector-port": { type: "string" },
    agent: { type: "string" },
    "browser-executable": { type: "string" },
  },
});
if (!parsed) process.exit(0);
const debugPort = Number(parsed.values["debug-port"]);
const inspectorPort = Number(parsed.values["inspector-port"]);
const agentName = parsed.values.agent ?? "Chief";
const browserExecutable = parsed.values["browser-executable"];
assert.ok(Number.isInteger(debugPort) && Number.isInteger(inspectorPort), USAGE);

mkdirSync(OUT, { recursive: true });
const main = await InspectorClient.connect(inspectorPort);
const browser = await chromium.connectOverCDP(`http://127.0.0.1:${debugPort}`);
const page = mainPage();
const { checks, step } = createChecks(() => page);

function mainPage(): Page {
  const found = browser
    .contexts()
    .flatMap((context) => context.pages())
    .find((candidate) => {
      const url = candidate.url();
      return (
        url.startsWith("http") &&
        !url.includes("helper.html") &&
        !url.includes("window=chat") &&
        !url.includes("#/island")
      );
    });
  assert.ok(found, "The main window page is not open.");
  return found;
}

async function openedUrls(): Promise<string[]> {
  const value = await main.evaluate(`globalThis.${RECORDER}.opened`);
  return Array.isArray(value) ? value.filter(isString) : [];
}

async function waitForOpened(count: number): Promise<string> {
  const opened = await until(page, `${count} browser opens`, openedUrls, (urls) => urls.length >= count);
  const url = opened[count - 1];
  assert.ok(url, `Open number ${count} was not recorded.`);
  return url;
}

function checkCopy(url: string, folder: string, markup: string): string {
  assert.ok(url.startsWith("file://"), `The browser got ${url}, not a file URL.`);
  const file = fileURLToPath(url);
  assert.equal(dirname(file), folder, "The copy is not in the HTML preview folder of the profile.");
  assert.match(file, /html-preview-[0-9a-f-]{36}\.html$/u);
  assert.ok(existsSync(file), "The copy file does not exist.");
  const text = readFileSync(file, "utf8");
  const policy = `<meta http-equiv="Content-Security-Policy" content="${CHAT_HTML_PREVIEW_POLICY}">`;
  const policyAt = text.indexOf(policy);
  const headEnd = text.indexOf("</head>");
  const markupAt = text.indexOf(markup);
  assert.ok(text.startsWith("<!doctype html>"), "The copy does not start with a doctype.");
  assert.ok(policyAt > 0 && policyAt < headEnd, "The Content-Security-Policy is not in the head.");
  assert.ok(markupAt > headEnd, "The HTML of the block is not in the body after the policy.");
  assert.ok(CHAT_HTML_PREVIEW_POLICY.includes("default-src 'none'"), "The policy does not block scripts.");
  if (process.platform !== "win32") assert.equal(statSync(file).mode & 0o777, 0o600, "The copy is readable by others.");
  return file;
}

async function rejected(payload: string): Promise<string> {
  const outcome = await page.evaluate(
    async (expression) =>
      window.codebot
        .openHtmlInBrowser(JSON.parse(expression))
        .then(() => "accepted")
        .catch((error: unknown) => (error instanceof Error ? error.message : String(error))),
    payload,
  );
  assert.ok(outcome !== "accepted", "The main process accepted an invalid payload.");
  return outcome;
}

const report: { agent: string; folder?: string } = { agent: agentName };
try {
  const userData = await main.evaluate(
    `(() => { const { shell, app } = require("electron"); globalThis.${RECORDER} = { original: shell.openExternal, opened: [] }; shell.openExternal = async (url) => { globalThis.${RECORDER}.opened.push(url); }; return app.getPath("userData"); })()`,
  );
  assert.ok(isString(userData), "The main process did not name its profile folder.");
  const folder = join(userData, "html-previews");
  report.folder = folder;
  mkdirSync(folder, { recursive: true, mode: 0o700 });
  const oldCopy = join(folder, `html-preview-${randomUUID()}.html`);
  const otherFile = join(folder, "keep-me.txt");
  writeFileSync(oldCopy, "old");
  writeFileSync(otherFile, "other");
  const twoDaysAgo = new Date(Date.now() - 2 * DAY_MS);
  utimesSync(oldCopy, twoDaysAgo, twoDaysAgo);

  await step(`open the chat of ${agentName}`, async () => {
    const agent = page.getByRole("button", { name: new RegExp(`^${agentName}\\b`) }).first();
    await agent.waitFor({ state: "visible", timeout: 60_000 });
    await agent.click();
    await page.locator(".message-preview").first().waitFor({ state: "visible", timeout: 60_000 });
  });

  const card = page.locator(".message-preview").filter({ hasText: "HTML" }).first();
  let firstCopy = "";
  await step("the HTML card has an Open in browser button and a click writes a safe copy", async () => {
    await card.scrollIntoViewIfNeeded();
    await card.getByRole("button", { name: BUTTON }).click();
    firstCopy = checkCopy(await waitForOpened(1), folder, SEED_MARKUP);
    await card.screenshot({ path: join(OUT, "card.png") });
    return firstCopy;
  });

  await step("old copies are removed and other files stay", async () => {
    assert.equal(existsSync(oldCopy), false, "The copy from two days ago is still there.");
    assert.equal(existsSync(otherFile), true, "A file that is not a copy was removed.");
  });

  await step("the expanded view has an Open in browser button that writes a new copy", async () => {
    await card.getByRole("button", { name: "Expand" }).click();
    const dialog = page.getByRole("dialog");
    await dialog.getByRole("button", { name: BUTTON }).click();
    const secondCopy = checkCopy(await waitForOpened(2), folder, SEED_MARKUP);
    assert.notEqual(secondCopy, firstCopy, "The expanded view used the same file.");
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "hidden", timeout: 10_000 });
    return secondCopy;
  });

  if (browserExecutable)
    await step("a browser runs no script and loads nothing from the network in a copy", async () => {
      const markup = '<p id="state">static</p>';
      const html = `${markup}<script>document.getElementById("state").textContent = "script ran";</script><img src="https://example.com/pixel.png"><link rel="stylesheet" href="https://example.com/style.css">`;
      await page.evaluate((payload) => window.codebot.openHtmlInBrowser(payload), html);
      const file = checkCopy(await waitForOpened(3), folder, markup);
      const headless = await chromium.launch({ executablePath: browserExecutable, headless: true });
      try {
        const tab = await headless.newPage();
        const loaded: string[] = [];
        const blocked: string[] = [];
        const refusals: string[] = [];
        tab.on("requestfinished", (request) => {
          if (!request.url().startsWith("file:")) loaded.push(request.url());
        });
        tab.on("requestfailed", (request) => {
          blocked.push(`${request.url()} ${request.failure()?.errorText ?? ""}`);
        });
        tab.on("console", (message) => {
          if (message.text().includes("Content Security Policy")) refusals.push(message.text());
        });
        await tab.goto(pathToFileURL(file).href, { waitUntil: "load" });
        assert.equal(await tab.locator("#state").textContent(), "static", "The script ran in the browser.");
        await until(
          page,
          "two blocked network loads",
          async () => blocked.length,
          (count) => count >= 2,
        );
        assert.deepEqual(loaded, [], "The browser loaded a page part from the network.");
        assert.ok(
          blocked.every((entry) => / (?:csp|net::ERR_BLOCKED_BY_CSP)$/u.test(entry)),
          `A load failed for another reason: ${blocked.join(", ")}`,
        );
        await until(
          page,
          "Content Security Policy refusals",
          async () => refusals.length,
          (count) => count >= 3,
        );
        return `${blocked.join(", ")}; ${refusals.length} refusals`;
      } finally {
        await headless.close();
      }
    });

  await step("the main process refuses an empty, a too long and a non-text payload", async () => {
    const before = (await openedUrls()).length;
    const errors = [
      await rejected(JSON.stringify("")),
      await rejected(JSON.stringify("a".repeat(INPUT_LIMITS.htmlBrowserCopy + 1))),
      await rejected(JSON.stringify(42)),
    ];
    const opened = await openedUrls();
    assert.equal(opened.length, before, "An invalid payload opened the browser.");
    return errors.join(" | ");
  });
} finally {
  await main
    .evaluate(
      `(() => { const state = globalThis.${RECORDER}; if (state) require("electron").shell.openExternal = state.original; return true; })()`,
    )
    .catch(() => undefined);
  main.close();
  await browser.close().catch(() => undefined);
}

const passed = checks.every((check) => check.passed);
writeFileSync(join(OUT, "report.json"), `${JSON.stringify({ ...report, passed, checks }, null, 2)}\n`);
process.stdout.write(`${passed ? "PASS" : "FAIL"} ${join(OUT, "report.json")}\n`);
process.exit(passed ? 0 : 1);
