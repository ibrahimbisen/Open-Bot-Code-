import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import { en } from "@codebot/i18n";
import type { Page } from "playwright-core";
import { createChecks } from "./app-e2e-support";
import { ChannelClient, connectChannelE2e, waitFor, writeReport } from "./channel-e2e-support";

const NAME = "channel-archive";
const OUT = resolve(import.meta.dirname, `../.codebot-build/${NAME}`);
const SERVER_ID = "local";
const ARCHIVED_KEY = `codebot:archived-channels:${SERVER_ID}`;
const SETTLE_MS = 120_000;
const RUN_TAG = Date.now().toString(36).slice(-4);
const CHANNEL_NAME = `Archive check ${RUN_TAG}`;
const CONTROL_NAME = `Kept channel ${RUN_TAG}`;
const FOLDER_NAME = "Archive check folder";

const session = await connectChannelE2e("channel-archive-e2e");
const { page } = session;
const client = new ChannelClient(page);
const { checks, step } = createChecks(() => page);
const pageErrors: string[] = [];
const screens: string[] = [];
page.on("pageerror", (error) => pageErrors.push(error.message));
mkdirSync(OUT, { recursive: true });

const sidebar = (current: Page) => current.locator("#agent-sidebar");
const rowOf = (current: Page, name: string) =>
  sidebar(current).locator(".channel-row").filter({ hasText: name }).first();
const channelRow = (current: Page) => rowOf(current, CHANNEL_NAME);
let folderId: string | null = null;
const sectionHeader = (current: Page) =>
  sidebar(current).locator(`section[data-section-id="${folderId}"] > header .sidebar-section-toggle`);
const menuItem = (current: Page, name: string | RegExp) => current.getByRole("menuitem", { name }).first();

async function screen(name: string): Promise<void> {
  const path = resolve(OUT, `${name}.png`);
  await page.screenshot({ path });
  screens.push(path);
}

async function rowShown(): Promise<boolean> {
  return channelRow(page).isVisible();
}

async function reloadSidebar(): Promise<void> {
  await page.reload();
  await sidebar(page).waitFor({ state: "visible" });
  await rowOf(page, CONTROL_NAME).waitFor({ state: "visible", timeout: 60_000 });
}

async function savedArchive(): Promise<string[]> {
  return page.evaluate((key) => JSON.parse(window.localStorage.getItem(key) ?? "[]"), ARCHIVED_KEY);
}

async function messageIds(channelId: string): Promise<string[]> {
  return (await client.read(channelId)).messages.map((message) => message.id);
}

async function settled(channelId: string): Promise<void> {
  await waitFor(
    page,
    "the channel has no running task",
    () => client.summary(channelId),
    (summary) => summary.activeTasks === 0,
    SETTLE_MS,
  );
}

async function useFakeCodex(agentIds: string[]): Promise<void> {
  const models = await waitFor(
    page,
    "the fake Codex models are listed",
    () => page.evaluate(() => window.codebot.agent.listModels()),
    (listed) => listed.some((model) => model.provider === "codex"),
  );
  const choice = models.find((model) => model.provider === "codex");
  assert.ok(choice);
  const reasoningEffort = choice.supportedReasoningEfforts.includes("low") ? "low" : choice.defaultReasoningEffort;
  for (const agentId of agentIds)
    await client.update(agentId, { provider: "codex", model: choice.id, reasoningEffort });
}

async function openArchivedChannelMenu(): Promise<void> {
  await sectionHeader(page).click({ button: "right" });
  await menuItem(page, new RegExp(`^${en["sidebar.archived.channels"]}`)).hover();
  await menuItem(page, new RegExp(`^${CHANNEL_NAME}`)).hover();
}

let channelId = "";
let leadId = "";
let keptIds: string[] = [];
try {
  await step("the channels feature is on and a test channel has a message", async () => {
    await page.evaluate(() =>
      window.codebot.hostAdmin.setAdvancedFeature({ feature: "channels", enabled: true }, "local"),
    );
    await page.evaluate((key) => window.localStorage.removeItem(key), ARCHIVED_KEY);
    const agents = await client.agents();
    const [lead, second] = agents;
    assert.ok(lead && second, `The test needs two agents; there are ${agents.length}.`);
    leadId = lead.id;
    await useFakeCodex([lead.id, second.id]);
    const channel = await client.create(CHANNEL_NAME, [lead.id, second.id], lead.id);
    channelId = channel.id;
    const control = await client.create(CONTROL_NAME, [lead.id, second.id], lead.id);
    await client.send(channelId, "Reply with the single word ready. Do not use tools.", lead.id);
    await settled(channelId);
    keptIds = await messageIds(channelId);
    assert.ok(keptIds.length > 0, "The channel has no message.");
    const layout = await page.evaluate(
      (name) => window.codebot.agent.mutateSidebarLayout({ type: "create", name }),
      FOLDER_NAME,
    );
    folderId = layout.sections.find((section) => section.name === FOLDER_NAME)?.id ?? null;
    assert.ok(folderId, "The test folder was not made.");
    for (const id of [channelId, control.id]) {
      await page.evaluate(
        (input) =>
          window.codebot.agent.mutateSidebarLayout({ type: "assign", agentId: input.id, sectionId: input.folderId }),
        { id, folderId },
      );
    }
    await reloadSidebar();
    await channelRow(page).waitFor({ state: "visible" });
    await screen("1-listed");
    return `${keptIds.length} messages`;
  });

  await step("Archive channel in the row menu hides the channel from the sidebar list", async () => {
    await channelRow(page).click({ button: "right" });
    const archive = menuItem(page, en["sidebar.channelMenu.archive"]);
    await archive.waitFor({ state: "visible" });
    await screen("2-row-menu");
    await archive.click();
    await waitFor(page, "the channel row goes away", rowShown, (shown) => !shown, 10_000);
    assert.ok(await rowOf(page, CONTROL_NAME).isVisible(), "The other channel left the list too.");
    assert.deepEqual(await savedArchive(), [channelId]);
    const summary = await client.summary(channelId);
    assert.equal(summary.archived, false, "The channel was deleted on the server, not archived for this user.");
    await screen("3-archived");
  });

  await step("the archive stays after the page loads again", async () => {
    await reloadSidebar();
    await sectionHeader(page).waitFor({ state: "visible" });
    assert.equal(await rowShown(), false, "The archived channel shows again after a page load.");
  });

  await step("a new message keeps the channel archived and is saved", async () => {
    await client.send(channelId, "Reply with the single word later. Do not use tools.", leadId);
    await settled(channelId);
    const ids = await messageIds(channelId);
    assert.ok(ids.length > keptIds.length, "The new message is not in the channel.");
    keptIds = ids;
    assert.equal(await rowShown(), false, "The new message moved the channel back into the list.");
  });

  await step("the section menu lists the channel under Archived channels", async () => {
    await openArchivedChannelMenu();
    await menuItem(page, en["sidebar.channelMenu.unarchive"]).waitFor({ state: "visible" });
    await screen("4-archived-menu");
  });

  await step("Open chat opens the archived channel and keeps it archived", async () => {
    await menuItem(page, en["sidebar.archived.open"]).click();
    await page.locator(".channel-header-copy").filter({ hasText: CHANNEL_NAME }).first().waitFor({ state: "visible" });
    assert.equal(await rowShown(), false, "Opening the channel moved it back into the list.");
    await screen("5-opened");
  });

  await step("Unarchive brings the channel back with all its messages", async () => {
    await openArchivedChannelMenu();
    await menuItem(page, en["sidebar.channelMenu.unarchive"]).click();
    await waitFor(page, "the channel row comes back", rowShown, (shown) => shown, 10_000);
    assert.deepEqual(await savedArchive(), []);
    const ids = await messageIds(channelId);
    const lost = keptIds.filter((id) => !ids.includes(id));
    assert.deepEqual(lost, [], "Messages are missing after unarchive.");
    await screen("6-unarchived");
    return `${ids.length} messages kept`;
  });

  await step("the page had no script error", async () => {
    assert.deepEqual(pageErrors, []);
  });
} finally {
  await page.keyboard.press("Escape").catch(() => undefined);
  await page.evaluate((key) => window.localStorage.removeItem(key), ARCHIVED_KEY).catch(() => undefined);
  if (folderId) {
    const sectionId = folderId;
    await page
      .evaluate((id) => window.codebot.agent.mutateSidebarLayout({ type: "delete", sectionId: id }), sectionId)
      .catch(() => undefined);
  }
  await client.cleanup();
  const path = writeReport(NAME, { channel: CHANNEL_NAME, checks, screens, pageErrors });
  process.stdout.write(`report: ${path}\n`);
  await session.close();
}

const failed = checks.filter((check) => !check.passed);
if (failed.length > 0) {
  process.stdout.write(`${failed.length} of ${checks.length} checks failed.\n`);
  process.exit(1);
}
process.stdout.write(`${checks.length} checks passed.\n`);
process.exit(0);
