import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { chromium, type Page } from "playwright-core";

const OUT = resolve(import.meta.dirname, "../.codebot-build/explorer-drafts-e2e");
const STORY = "app--playground";
const FILE_PATH = "/home/dev/acme-shop/.gitignore";
const WAIT_MS = 20_000;
const HEADER = ".conversation-panel > .side-panel-header";
const MENU_ITEMS = "[role=menu][data-expanded] [role=menuitem].side-panel-menu-item";

function option(name: string): string | undefined {
  return process.argv.find((arg) => arg.startsWith(`--${name}=`))?.slice(name.length + 3);
}
const storybook = option("storybook")?.replace(/\/$/, "");
const browserExecutable = option("browser-executable");
assert.ok(storybook, "Pass --storybook=<url> from `bun run storybook`.");

const checks: { name: string; passed: boolean; detail?: string }[] = [];
const report: { passed: boolean; checks: typeof checks; errors: string[] } = { passed: false, checks, errors: [] };

const explorer = (page: Page) => page.locator("#explorer-panel");
const editorLines = (page: Page) => explorer(page).locator(".monaco-editor .view-lines").first();
const backButton = (page: Page) => explorer(page).getByRole("button", { name: "Back to the list", exact: true });
const tab = (page: Page, name: string) => page.locator(`${HEADER} .side-panel-tab-select`).filter({ hasText: name });

async function addPane(page: Page, name: string): Promise<void> {
  const header = page.locator(HEADER);
  await header
    .getByRole("button", { name: "Add pane", exact: true })
    .or(header.getByRole("button", { name: "More actions", exact: true }))
    .first()
    .click();
  await page.locator(MENU_ITEMS).filter({ hasText: name }).first().click();
}

async function showExplorer(page: Page): Promise<void> {
  if (await explorer(page).isVisible()) return;
  const launch = page.getByRole("button", { name: "Open Explorer", exact: true });
  if (await launch.isVisible()) await launch.click();
  else if (await tab(page, "Explorer").isVisible()) await tab(page, "Explorer").click();
  else await addPane(page, "Explorer");
  await explorer(page).waitFor({ timeout: WAIT_MS });
}

async function typeUnsaved(page: Page, marker: string): Promise<void> {
  if (!(await backButton(page).isVisible())) {
    await explorer(page)
      .getByRole("treeitem", { name: /^\.gitignore/u })
      .click();
  }
  await editorLines(page).waitFor({ timeout: 120_000 });
  await editorLines(page).click();
  await page.keyboard.type(marker);
  await editorLines(page).getByText(marker).waitFor({ timeout: WAIT_MS });
  await explorer(page).getByRole("img", { name: "Unsaved changes" }).waitFor({ timeout: WAIT_MS });
}

async function editsKept(page: Page, marker: string): Promise<void> {
  await showExplorer(page);
  await editorLines(page).getByText(marker).waitFor({ timeout: WAIT_MS });
  await explorer(page).getByRole("img", { name: "Unsaved changes" }).waitFor({ timeout: WAIT_MS });
}

async function selectAgent(page: Page, name: string): Promise<void> {
  await page.locator(".sidebar").getByText(name, { exact: true }).first().click();
  await page.locator(".conversation-header").getByText(name, { exact: true }).first().waitFor({ timeout: WAIT_MS });
}

async function step(page: Page, name: string, run: () => Promise<void>): Promise<void> {
  try {
    await run();
    checks.push({ name, passed: true });
  } catch (error) {
    checks.push({ name, passed: false, detail: String(error).slice(0, 300) });
    process.stdout.write(`FAIL ${name}\n`);
    await page.screenshot({ path: join(OUT, "failed.png") });
    throw error;
  }
  process.stdout.write(`PASS ${name}\n`);
}

mkdirSync(OUT, { recursive: true });
const browser = await chromium.launch(
  browserExecutable ? { executablePath: browserExecutable } : { channel: "chrome" },
);
try {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  page.on("pageerror", (error) => report.errors.push(error.stack ?? String(error)));
  await page.goto(`${storybook}/iframe.html?id=${STORY}&viewMode=story`, {
    timeout: 120_000,
    waitUntil: "domcontentloaded",
  });
  const toggle = page.locator(".side-panel-toggle");
  await toggle.waitFor({ timeout: 120_000 });
  await toggle.click();
  await page.locator(".side-panel-launcher").waitFor({ timeout: WAIT_MS });
  await showExplorer(page);

  await step(page, "another side panel tab keeps the unsaved edits", async () => {
    await typeUnsaved(page, "EDITONE");
    await addPane(page, "Changes & Git");
    await page.locator("#explorer-git-panel").waitFor({ timeout: WAIT_MS });
    await editsKept(page, "EDITONE");
    await page.screenshot({ path: join(OUT, "kept.png") });
  });
  await step(page, "a collapsed panel keeps the unsaved edits", async () => {
    await typeUnsaved(page, "EDITTWO");
    await toggle.click();
    await explorer(page).waitFor({ state: "detached", timeout: WAIT_MS });
    await toggle.click();
    await editsKept(page, "EDITTWO");
  });
  await step(page, "a closed Explorer tab keeps the unsaved edits", async () => {
    await typeUnsaved(page, "EDITTHREE");
    await page.locator('.side-panel-tab-close[title="Close Explorer"]').click();
    await explorer(page).waitFor({ state: "detached", timeout: WAIT_MS });
    await editsKept(page, "EDITTHREE");
  });
  await step(page, "another chat does not show the edits, and the first chat keeps them", async () => {
    await typeUnsaved(page, "EDITFOUR");
    await selectAgent(page, "Research");
    await showExplorer(page);
    await explorer(page).getByRole("tree", { name: "File tree" }).waitFor({ timeout: WAIT_MS });
    assert.equal(await explorer(page).getByText("EDITFOUR").count(), 0);
    await selectAgent(page, "Chief");
    await editsKept(page, "EDITFOUR");
  });
  await step(page, "a save after the return writes the edits and clears the unsaved mark", async () => {
    await explorer(page).getByRole("button", { name: "Save", exact: true }).click();
    await explorer(page).getByRole("img", { name: "Unsaved changes" }).waitFor({ state: "detached", timeout: WAIT_MS });
    const saved = await page.evaluate(
      ([path]) => window.codebot.explorer.read({ scope: { agentId: "e2e" }, path }, "local"),
      [FILE_PATH] as const,
    );
    assert.ok(saved.text?.content.includes("EDITFOUR"), "the file does not have the edits");
    await tab(page, "Changes & Git").click();
    await showExplorer(page);
    await explorer(page).getByRole("tree", { name: "File tree" }).waitFor({ timeout: WAIT_MS });
  });
  await step(page, "a file that changed on disk in the meantime shows a warning and keeps the edits", async () => {
    await typeUnsaved(page, "EDITFIVE");
    await tab(page, "Changes & Git").click();
    await explorer(page).waitFor({ state: "detached", timeout: WAIT_MS });
    await page.evaluate(
      ([path]) =>
        window.codebot.explorer.write(
          {
            scope: { agentId: "e2e" },
            path,
            content: "changed\n",
            encoding: "utf8",
            bom: false,
            lineEnding: "lf",
            expected: null,
          },
          "local",
        ),
      [FILE_PATH] as const,
    );
    await editsKept(page, "EDITFIVE");
    await explorer(page).getByText("This file changed on disk.").waitFor({ timeout: WAIT_MS });
  });
  await step(page, "Back still asks, and Discard removes the edits for good", async () => {
    await backButton(page).click();
    const confirm = page.getByRole("button", { name: "Discard changes", exact: true });
    await confirm.waitFor({ timeout: WAIT_MS });
    await confirm.click();
    await explorer(page)
      .getByRole("treeitem", { name: /^\.gitignore/u })
      .waitFor({ timeout: WAIT_MS });
    await tab(page, "Changes & Git").click();
    await showExplorer(page);
    await explorer(page)
      .getByRole("treeitem", { name: /^\.gitignore/u })
      .click();
    await editorLines(page).getByText("changed").waitFor({ timeout: WAIT_MS });
    assert.equal(await editorLines(page).getByText("EDITFIVE").count(), 0);
  });
  checks.push({ name: "no page errors", passed: report.errors.length === 0 });
  report.passed = checks.every((entry) => entry.passed);
} catch (error) {
  report.errors.push(error instanceof Error ? (error.stack ?? error.message) : String(error));
} finally {
  await browser.close();
  writeFileSync(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  for (const error of report.errors) process.stdout.write(`${error}\n`);
  process.stdout.write(`passed: ${report.passed}. Report: ${join(OUT, "report.json")}\n`);
  if (!report.passed) process.exitCode = 1;
}
