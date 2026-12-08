import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import type { Page } from "playwright-core";
import { type AppCheck, createChecks, phaseOf, until } from "./app-e2e-support";
import { connectChannelE2e, writeReport } from "./channel-e2e-support";

const NAME = "sidebar-project-order";
const OUT = resolve(import.meta.dirname, `../.codebot-build/${NAME}`);
const STATE = join(OUT, "state.json");
const PLACEMENT_KEY = "codebot:project-folder-placement:local";
const RUN_TAG = Date.now().toString(36).slice(-4);

interface SavedState {
  projectId: string;
  projectsFolderId: string;
  hexisFolderId: string;
  checks: AppCheck[];
  screens: string[];
}

const phase = phaseOf(process.argv);
const { checks, step } = createChecks();
const screens: string[] = [];
mkdirSync(OUT, { recursive: true });

const sidebar = (page: Page) => page.locator("#agent-sidebar");
const sectionHeader = (page: Page, sectionId: string) =>
  sidebar(page).locator(`section[data-section-id="${sectionId}"] > header .sidebar-section-toggle`).first();
const projectSection = (projectId: string) => `project:${projectId}`;

async function screen(page: Page, name: string): Promise<void> {
  const path = resolve(OUT, `${name}.png`);
  await sidebar(page).screenshot({ path });
  screens.push(path);
}

function topLevelOrder(page: Page): Promise<string[]> {
  return page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>("#agent-sidebar section[data-section-id]")]
      .filter((section) => section.parentElement?.closest("section[data-section-id]") === null)
      .map((section) => section.dataset.sectionId ?? ""),
  );
}

function relativeOrder(order: readonly string[], wanted: readonly string[]): string[] {
  return order.filter((sectionId) => wanted.includes(sectionId));
}

async function waitForOrder(page: Page, wanted: readonly string[], label: string): Promise<string[]> {
  const order = await until(
    page,
    label,
    () => topLevelOrder(page),
    (current) => JSON.stringify(relativeOrder(current, wanted)) === JSON.stringify(wanted),
    20_000,
  );
  return relativeOrder(order, wanted);
}

async function dropAfter(page: Page, sourceId: string, targetId: string): Promise<void> {
  const target = sectionHeader(page, targetId);
  await target.scrollIntoViewIfNeeded();
  const box = await target.boundingBox();
  assert.ok(box, `The header of ${targetId} has no box.`);
  await sectionHeader(page, sourceId).dragTo(target, {
    targetPosition: { x: box.width / 2, y: box.height * 0.9 },
  });
}

interface Placement {
  parentId: string | null;
  beforeSectionId: string | null;
}

async function savedPlacement(page: Page, projectId: string): Promise<Placement | null> {
  return page.evaluate(
    (input) => {
      const entry = JSON.parse(window.localStorage.getItem(input.key) ?? "{}")[input.projectId];
      if (!entry || typeof entry !== "object") return null;
      const text = (value: unknown) => (typeof value === "string" ? value : null);
      return { parentId: text(entry.parentId), beforeSectionId: text(entry.beforeSectionId) };
    },
    { key: PLACEMENT_KEY, projectId },
  );
}

async function reloadSidebar(page: Page, projectId: string): Promise<void> {
  await page.reload();
  await sidebar(page).waitFor({ state: "visible", timeout: 60_000 });
  await sectionHeader(page, projectSection(projectId)).waitFor({ state: "visible", timeout: 60_000 });
}

async function quitApp(page: Page): Promise<void> {
  const browser = page.context().browser();
  if (!browser) return;
  const cdp = await browser.newBrowserCDPSession();
  const disconnected = new Promise<void>((done) => browser.once("disconnected", () => done()));
  void cdp.send("Browser.close").catch(() => undefined);
  await Promise.race([disconnected, new Promise((done) => setTimeout(done, 30_000))]);
}

let quitRequested = false;

async function firstPhase(page: Page): Promise<void> {
  const setup: { state: Omit<SavedState, "checks" | "screens"> | null } = { state: null };
  await step("a new project Personal shows above two folders Projects and Hexis", async () => {
    const created = await page.evaluate(async (tag) => {
      const first = await window.codebot.agent.mutateSidebarLayout({ type: "create", name: `Projects ${tag}` });
      const second = await window.codebot.agent.mutateSidebarLayout({ type: "create", name: `Hexis ${tag}` });
      return {
        projectsFolderId: first.sections.find((section) => section.name === `Projects ${tag}`)?.id ?? "",
        hexisFolderId: second.sections.find((section) => section.name === `Hexis ${tag}`)?.id ?? "",
      };
    }, RUN_TAG);
    assert.ok(created.projectsFolderId && created.hexisFolderId, "The test folders were not made.");
    const folder = resolve(OUT, `personal-${RUN_TAG}`);
    mkdirSync(folder, { recursive: true });
    const detail = await page.evaluate(
      (input) =>
        window.codebot.projects.create({
          name: input.name,
          mainFolder: input.folder,
          accessLevel: "open",
          agents: [{ name: "Notes", role: "Personal notes" }],
        }),
      { name: "Personal", folder },
    );
    setup.state = { projectId: detail.project.id, ...created };
    await page.evaluate((key) => window.localStorage.removeItem(key), PLACEMENT_KEY);
    await reloadSidebar(page, detail.project.id);
    const order = await waitForOrder(
      page,
      [projectSection(detail.project.id), created.projectsFolderId, created.hexisFolderId],
      "Personal is first by default",
    );
    await screen(page, "1-personal-on-top");
    return order.join(" > ");
  });
  const { state } = setup;
  if (!state) return;
  const { projectId, projectsFolderId, hexisFolderId } = state;
  const personal = projectSection(projectId);

  await step("a drag puts Personal under Projects, between the two folders", async () => {
    await dropAfter(page, personal, projectsFolderId);
    const order = await waitForOrder(
      page,
      [projectsFolderId, personal, hexisFolderId],
      "Personal is between Projects and Hexis",
    );
    await screen(page, "2-personal-under-projects");
    return order.join(" > ");
  });

  await step("a drag puts Personal under Hexis, at the end", async () => {
    await dropAfter(page, personal, hexisFolderId);
    const order = await waitForOrder(page, [projectsFolderId, hexisFolderId, personal], "Personal is last");
    assert.deepEqual(await savedPlacement(page, projectId), { parentId: null, beforeSectionId: null });
    await screen(page, "3-personal-last");
    return order.join(" > ");
  });

  await step("a drag of the folder Projects under Personal keeps Personal above it", async () => {
    await dropAfter(page, projectsFolderId, personal);
    const order = await waitForOrder(page, [hexisFolderId, personal, projectsFolderId], "Projects is under Personal");
    const saved = await page.evaluate(() => window.codebot.agent.getSidebarLayout());
    assert.deepEqual(
      relativeOrder(saved.order, [projectsFolderId, hexisFolderId]),
      [hexisFolderId, projectsFolderId],
      "The server order of the folders did not change.",
    );
    await screen(page, "4-projects-under-personal");
    return order.join(" > ");
  });

  await step("the order stays after the page loads again", async () => {
    await reloadSidebar(page, projectId);
    const order = await waitForOrder(page, [hexisFolderId, personal, projectsFolderId], "the order after a reload");
    return order.join(" > ");
  });

  writeFileSync(STATE, `${JSON.stringify({ ...state, checks, screens } satisfies SavedState, null, 2)}\n`);
  quitRequested = checks.every((entry) => entry.passed);
}

async function secondPhase(page: Page): Promise<void> {
  assert.ok(existsSync(STATE), "The first phase left no state.");
  const state: SavedState = JSON.parse(readFileSync(STATE, "utf8"));
  checks.push(...state.checks);
  screens.push(...state.screens);
  const personal = projectSection(state.projectId);
  try {
    await step("after an app restart Personal stays between Hexis and Projects", async () => {
      await sidebar(page).waitFor({ state: "visible", timeout: 60_000 });
      await sectionHeader(page, personal).waitFor({ state: "visible", timeout: 60_000 });
      const order = await waitForOrder(
        page,
        [state.hexisFolderId, personal, state.projectsFolderId],
        "the order after a restart",
      );
      await screen(page, "5-after-restart");
      return order.join(" > ");
    });
  } finally {
    await page
      .evaluate(async (input) => {
        await window.codebot.projects.delete(input.projectId);
        for (const sectionId of [input.projectsFolderId, input.hexisFolderId])
          await window.codebot.agent.mutateSidebarLayout({ type: "delete", sectionId });
      }, state)
      .catch(() => undefined);
  }
}

const session = await connectChannelE2e(`${NAME}-e2e`);
const { page } = session;
const pageErrors: string[] = [];
page.on("pageerror", (error) => pageErrors.push(error.message));
try {
  if (phase === "second") await secondPhase(page);
  else await firstPhase(page);
  await step("the page had no script error", async () => {
    assert.deepEqual(pageErrors, []);
  });
} catch (error) {
  checks.push({
    name: "the scenario finished",
    passed: false,
    detail: error instanceof Error ? error.message : String(error),
  });
} finally {
  if (quitRequested) await quitApp(page).catch(() => undefined);
  else await session.close().catch(() => undefined);
}
const passed = checks.length > 0 && checks.every((entry) => entry.passed);
if (phase !== "first" || !passed) {
  const reportPath = writeReport(NAME, { passed: passed && phase === "second", checks, screens, pageErrors });
  process.stdout.write(`report: ${reportPath}\n`);
}
process.exit(passed ? 0 : 1);
