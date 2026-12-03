import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { translateFor } from "@codebot/i18n";
import { chromium, type Locator, type Page } from "playwright-core";

const OUT = resolve(import.meta.dirname, "../.codebot-build/schedule-view-buttons-e2e");
const t = translateFor("en");
const storybook = process.argv.find((arg) => arg.startsWith("--storybook="))?.slice("--storybook=".length);
assert.ok(storybook, "Pass --storybook=<url> with the URL that `bun run storybook` reports.");

const VIEWS = {
  day: t("routine.calendar.viewDay"),
  week: t("routine.calendar.viewWeek"),
  month: t("routine.calendar.viewMonth"),
};
type View = keyof typeof VIEWS;

interface Check {
  name: string;
  passed: boolean;
  detail?: string;
}

const checks: Check[] = [];
const pageErrors: string[] = [];

async function step(name: string, run: () => Promise<void>): Promise<void> {
  try {
    await run();
    checks.push({ name, passed: true });
    process.stdout.write(`ok   ${name}\n`);
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    checks.push({ name, passed: false, detail });
    process.stdout.write(`FAIL ${name}: ${detail}\n`);
  }
}

async function center(target: Locator): Promise<{ x: number; y: number }> {
  const box = await target.boundingBox();
  assert.ok(box, "The control is not on the page.");
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

async function mouseProblem(page: Page, target: Locator): Promise<string | null> {
  const point = await center(target);
  const hit = await target.evaluate((element, { x, y }) => {
    const top = document.elementFromPoint(x, y);
    if (!top || !(top === element || element.contains(top)))
      return `<${top?.tagName.toLowerCase()} class="${top?.className}"> takes the click`;
    return null;
  }, point);
  if (hit) return hit;
  return page.evaluate(({ x, y }) => {
    let drag: Element | null = null;
    for (const element of document.querySelectorAll("body *")) {
      const region = getComputedStyle(element).getPropertyValue("-webkit-app-region");
      if (region !== "drag" && region !== "no-drag") continue;
      const box = element.getBoundingClientRect();
      if (x < box.left || x >= box.right || y < box.top || y >= box.bottom) continue;
      drag = region === "drag" ? element : null;
    }
    return drag ? `The window drag region <${drag.className}> takes the click` : null;
  }, point);
}

async function reached(read: () => Promise<string | null>, wanted: string, what: string): Promise<void> {
  const limit = Date.now() + 5_000;
  let value = await read();
  while (value !== wanted && Date.now() < limit) {
    await new Promise((done) => setTimeout(done, 50));
    value = await read();
  }
  assert.equal(value, wanted, what);
}

mkdirSync(OUT, { recursive: true });
const browser = await chromium.launch();
try {
  const page = await browser.newPage({ viewport: { width: 1664, height: 1097 } });
  page.on("pageerror", (error) => pageErrors.push(error.message));
  await page.goto(`${storybook}/iframe.html?id=routines-calendar--in-window&viewMode=story`, {
    timeout: 600_000,
    waitUntil: "domcontentloaded",
  });
  const schedule = page.getByRole("region", { name: t("routine.calendar.title") });
  await schedule.waitFor({ timeout: 600_000 });
  const tab = (view: View) => schedule.getByRole("tab", { name: VIEWS[view], exact: true });
  const shows = async (view: View) => {
    await reached(() => schedule.getAttribute("data-view"), view, "The calendar shows the wrong view.");
    await reached(() => tab(view).getAttribute("aria-selected"), "true", "The wrong tab is selected.");
  };
  const range = schedule.locator(".routine-planner-range");
  const press = async (target: Locator) => {
    const problem = await mouseProblem(page, target);
    const { x, y } = await center(target);
    await page.mouse.click(x, y);
    assert.equal(problem, null, problem ?? undefined);
  };

  await page.screenshot({ path: resolve(OUT, "schedule.png") });

  for (const view of ["day", "month", "week"] as const) {
    await step(`Mouse: ${VIEWS[view]} changes the view`, async () => {
      await press(tab(view));
      await shows(view);
    });
    await page.screenshot({ path: resolve(OUT, `${view}.png`) });
  }

  await step("Keyboard: arrow keys change the view", async () => {
    await tab("week").focus();
    for (const [key, view] of [
      ["ArrowRight", "month"],
      ["ArrowLeft", "week"],
      ["ArrowLeft", "day"],
      ["ArrowRight", "week"],
    ] as const) {
      await page.keyboard.press(key);
      await shows(view);
    }
  });

  const thisWeek = (await range.textContent()) ?? "";
  for (const [label, name] of [
    ["Next", t("routine.calendar.nextWeek")],
    ["Previous", t("routine.calendar.previousWeek")],
  ] as const) {
    await step(`Mouse: ${label} moves one week`, async () => {
      const before = await range.textContent();
      await press(schedule.getByRole("button", { name, exact: true }));
      await reached(async () => String((await range.textContent()) !== before), "true", "The range did not change.");
    });
    await step(`Mouse: Today returns after ${label}`, async () => {
      if (label === "Previous") await press(schedule.getByRole("button", { name, exact: true }));
      await press(schedule.getByRole("button", { name: t("routine.calendar.today"), exact: true }));
      await reached(() => range.textContent(), thisWeek, "The range is not this week.");
    });
  }
  await step("The calendar body takes the pointer", async () => {
    assert.equal(await mouseProblem(page, schedule.locator(".routine-planner-body")), null);
  });
  await step("The calendar scrolls with the wheel", async () => {
    await page.setViewportSize({ width: 1664, height: 480 });
    const body = schedule.locator(".routine-planner-body");
    const { x, y } = await center(body);
    await page.mouse.move(x, y);
    await page.mouse.wheel(0, 120);
    const scrolled = () => body.evaluate((element) => String(element.scrollTop > 0));
    await reached(scrolled, "true", "The calendar did not scroll.");
    await page.setViewportSize({ width: 1664, height: 1097 });
  });
  await step("The top bar beside the Schedule title stays reachable", async () => {
    const buttons = page.locator(".sidebar-topbar button:visible");
    for (let index = 0; index < (await buttons.count()); index += 1)
      assert.equal(await mouseProblem(page, buttons.nth(index)), null);
  });
} finally {
  const passed = checks.length > 0 && checks.every((check) => check.passed);
  writeFileSync(resolve(OUT, "report.json"), `${JSON.stringify({ passed, checks, pageErrors }, null, 2)}\n`);
  await browser.close();
}
assert.ok(
  checks.every((check) => check.passed),
  "A check failed.",
);
