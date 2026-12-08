import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { AGENT_ROW_SIZES, type AgentRowSize } from "@codebot/contracts/app-appearance";
import type { CodeBotDesktopApi } from "@codebot/contracts/ipc";
import { en } from "@codebot/i18n";
import { createCodeBotLogger } from "@codebot/logging";
import type { Page } from "playwright-core";
import { assertMutationAllowed, connectToDevApp } from "./dev-automation/cdp-client";
import { readDevInstanceRecords } from "./dev-automation/instance-registry";

declare global {
  interface Window {
    codebot: CodeBotDesktopApi;
  }
}

const OUT = resolve(import.meta.dirname, "../.codebot-build/agent-row-size");
const CACHED_ROW_SIZE_KEY = "codebot.agentRowSize";
const SIZE_LABEL = {
  large: en["sidebar.rowSize.large"],
  medium: en["sidebar.rowSize.medium"],
  small: en["sidebar.rowSize.small"],
} as const satisfies Record<AgentRowSize, string>;

interface RowMetrics {
  sidebarSize: string | null;
  agent: string;
  rowHeight: number;
  avatarWidth: number;
  previewText: string;
  previewHeight: number;
}

const instances = readDevInstanceRecords().filter(
  (record) => record.service === "app" && resolve(record.projectRoot) === resolve(process.cwd()),
);
assert.equal(instances.length, 1, "Start one dev app for this worktree first.");
const instance = instances[0];
assert.ok(instance);
assertMutationAllowed({
  command: "agent-row-size-e2e",
  allowMutations: process.argv.includes("--allow-mutations"),
  instanceNamed: true,
  target: instance.instanceId,
});
const logger = createCodeBotLogger("agent-row-size-e2e");
const session = await connectToDevApp(instance.remoteDebuggingPort, logger, {
  expectedRendererPort: instance.rendererPort,
  ownerPid: instance.pid,
});

function settingsTitle(page: Page) {
  return page.getByRole("heading", { level: 1, name: en["app.settingsPage.title"], exact: true });
}

function rowSizeButton(page: Page) {
  return page.getByRole("button", { name: new RegExp(`^${en["sidebar.rowSize.title"]}( |$)`) });
}

async function openAppearanceSettings(page: Page) {
  if (!(await settingsTitle(page).isVisible()))
    await page.keyboard.press(process.platform === "darwin" ? "Meta+Comma" : "Control+Comma");
  await settingsTitle(page).waitFor();
  await page.getByRole("tab", { name: en["settings.appearance.title"], exact: true }).click();
  await rowSizeButton(page).waitFor();
}

async function closeSettings(page: Page) {
  await settingsTitle(page).focus();
  await page.keyboard.press("Escape");
  await settingsTitle(page).waitFor({ state: "hidden" });
}

async function chooseInSettings(page: Page, size: AgentRowSize) {
  await openAppearanceSettings(page);
  await rowSizeButton(page).click();
  await page.getByRole("option", { name: SIZE_LABEL[size], exact: true }).click();
  await page.waitForFunction(
    async (expected) => (await window.codebot.getAppAppearancePreference()).agentRowSize === expected,
    size,
  );
  await closeSettings(page);
  await waitForSidebarSize(page, size);
}

async function waitForSidebarSize(page: Page, size: AgentRowSize) {
  await page.waitForFunction(
    (expected) => document.getElementById("agent-sidebar")?.dataset.rowSize === expected,
    size,
  );
}

function rowMetrics(page: Page): Promise<RowMetrics | null> {
  return page.evaluate(() => {
    const sidebar = document.getElementById("agent-sidebar");
    const rows = [...(sidebar?.querySelectorAll<HTMLElement>(".sidebar-agent-item .agent-row") ?? [])];
    const row = rows.find((candidate) => candidate.querySelector(".agent-row-preview")?.textContent?.trim()) ?? rows[0];
    if (!sidebar || !row) return null;
    const preview = row.querySelector<HTMLElement>(".agent-row-preview");
    return {
      sidebarSize: sidebar.dataset.rowSize ?? null,
      agent: row.querySelector(".agent-row-name strong")?.textContent ?? "",
      rowHeight: row.getBoundingClientRect().height,
      avatarWidth: row.querySelector(".agent-row-avatar")?.getBoundingClientRect().width ?? 0,
      previewText: preview?.textContent?.trim() ?? "",
      previewHeight: preview?.getBoundingClientRect().height ?? 0,
    };
  });
}

async function measure(page: Page, size: AgentRowSize): Promise<RowMetrics> {
  const metrics = await rowMetrics(page);
  assert.ok(metrics, "The sidebar shows no agent.");
  assert.equal(metrics.sidebarSize, size);
  await page.locator("#agent-sidebar").screenshot({ path: resolve(OUT, `row-size-${size}.png`) });
  return metrics;
}

mkdirSync(OUT, { recursive: true });
const page = session.page;
const original = (await page.evaluate(() => window.codebot.getAppAppearancePreference())).agentRowSize;
const measured: Partial<Record<AgentRowSize, RowMetrics>> = {};
const checks = { followsSavedChange: false, keptAfterReload: false };
try {
  await page.locator("#agent-sidebar").waitFor();
  for (const size of AGENT_ROW_SIZES) {
    await chooseInSettings(page, size);
    measured[size] = await measure(page, size);
  }
  const { large, medium, small } = measured;
  assert.ok(large && medium && small);
  assert.ok(large.previewText !== "", "The agent in the check has no last message.");
  assert.ok(large.previewHeight > 0, "Large does not show the last message.");
  assert.equal(medium.previewHeight, 0, "Medium shows the last message.");
  assert.equal(small.previewHeight, 0, "Small shows the last message.");
  assert.ok(medium.rowHeight < large.rowHeight, "Medium rows are not lower than Large rows.");
  assert.ok(small.rowHeight < medium.rowHeight, "Small rows are not lower than Medium rows.");
  assert.ok(small.avatarWidth < medium.avatarWidth, "Small pictures are not smaller than Medium pictures.");

  await page.evaluate(() => window.codebot.setAppAppearancePreference({ agentRowSize: "large" }));
  await waitForSidebarSize(page, "large");
  checks.followsSavedChange = true;

  await page.evaluate(() => window.codebot.setAppAppearancePreference({ agentRowSize: "small" }));
  await waitForSidebarSize(page, "small");
  await page.evaluate((key) => window.localStorage.removeItem(key), CACHED_ROW_SIZE_KEY);
  await page.reload();
  await page.locator("#agent-sidebar").waitFor();
  await waitForSidebarSize(page, "small");
  checks.keptAfterReload = (await rowMetrics(page))?.sidebarSize === "small";
  assert.equal(checks.keptAfterReload, true);
} finally {
  await page.screenshot({ path: resolve(OUT, "last.png") });
  await page.evaluate((size) => window.codebot.setAppAppearancePreference({ agentRowSize: size }), original);
  writeFileSync(resolve(OUT, "report.json"), `${JSON.stringify({ original, measured, checks }, null, 2)}\n`);
  await session.close();
}
logger.info(`Checked Large, Medium and Small agent rows. Wrote ${resolve(OUT, "report.json")}.`);
