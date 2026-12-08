import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { chromium, type Page } from "playwright-core";

const OUT = resolve(import.meta.dirname, "../.codebot-build/chat-search-long-chat-e2e");
const SCROLL = ".conversation-scroll";
const SEARCH_INPUT = ".chat-search-input";
const CURRENT_HIGHLIGHT = "codebot-chat-search-current";
const TOLERANCE = 3;
const WHEEL_STEP = 300;
const WAIT_MS = 8_000;

const STORIES = [60, 80, 150].map((length) => ({
  id: `conversation-conversation--search-in-${length}-messages`,
  length,
}));
const STREAMING_STORY = "conversation-conversation--streaming-while-reading-history-of-80-messages";

type StoryCase = (typeof STORIES)[number];

const storybook = option("storybook");
assert.ok(storybook, "Pass --storybook=<url> with the URL that `bun run storybook` reports.");
const channel = option("channel") ?? "chrome";
const lengths = option("lengths")?.split(",").map(Number);

function option(name: string): string | undefined {
  return process.argv.find((arg) => arg.startsWith(`--${name}=`))?.slice(name.length + 3);
}

const messageId = (step: number) => `reading-history-${step}`;
const stepQuery = (step: number) => `check step ${step} of`;

interface Shown {
  messageId: string;
  query: string;
  waitedMs: number;
  rowsInPage: number;
  centreOffset: number;
}

interface ScrollUp {
  steps: number;
  jumps: Array<{ step: number; moved: number }>;
}

interface StreamingResult {
  openAtLatest?: number;
  follows?: number;
  scrollUp?: ScrollUp;
  anchorMovedWhileGrowing?: number;
  followsAfterLatest?: number;
  error?: string;
}

interface StoryResult {
  openAtLatest?: number;
  scrollUp?: ScrollUp;
  search?: Shown[];
  steps?: Array<Shown & { key: string }>;
  shownAgain?: Shown & { scrollTopMoved: number };
  closedHighlights?: number;
  followsAfterLatest?: number;
  error?: string;
}

const report: {
  stories: Record<string, StoryResult>;
  streaming: StreamingResult;
  pageErrors: string[];
  passed: boolean;
} = { stories: {}, streaming: {}, pageErrors: [], passed: false };

function distanceFromBottom(page: Page): Promise<number> {
  return page.evaluate((scrollSelector) => {
    const scroll = document.querySelector<HTMLElement>(scrollSelector);
    if (!scroll) throw new Error("The conversation is missing.");
    return scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight;
  }, SCROLL);
}

async function waitForGrowth(page: Page): Promise<void> {
  const from = await page.evaluate(
    (scrollSelector) => document.querySelector(scrollSelector)?.scrollHeight ?? 0,
    SCROLL,
  );
  await page.waitForFunction(
    ([scrollSelector, height]) => (document.querySelector(scrollSelector)?.scrollHeight ?? 0) > height + 100,
    [SCROLL, from] as const,
    { timeout: WAIT_MS },
  );
  await page.evaluate(
    () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(undefined)))),
  );
}

async function scrollUp(page: Page): Promise<ScrollUp> {
  const result: ScrollUp = { steps: 0, jumps: [] };
  for (let step = 0; step < 12; step += 1) {
    const before = await page.evaluate((scrollSelector) => {
      const scroll = document.querySelector<HTMLElement>(scrollSelector);
      if (!scroll) throw new Error("The conversation is missing.");
      const view = scroll.getBoundingClientRect();
      const row = [...scroll.querySelectorAll<HTMLElement>("[data-chat-search-message]")].find((candidate) => {
        const box = candidate.getBoundingClientRect();
        return box.top > view.top && box.bottom < view.bottom;
      });
      return row
        ? { id: row.dataset.chatSearchMessage ?? "", top: row.getBoundingClientRect().top, scrollTop: scroll.scrollTop }
        : undefined;
    }, SCROLL);
    if (!before || before.scrollTop <= 0) break;
    await page.mouse.wheel(0, -WHEEL_STEP);
    await page.waitForFunction(([scrollSelector, from]) => document.querySelector(scrollSelector)?.scrollTop !== from, [
      SCROLL,
      before.scrollTop,
    ] as const);
    await page.evaluate(
      () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(undefined)))),
    );
    const after = await page.evaluate(
      (id) => document.querySelector<HTMLElement>(`[data-chat-search-message="${id}"]`)?.getBoundingClientRect().top,
      before.id,
    );
    const moved = after === undefined ? Number.NaN : Math.round(after - before.top);
    result.steps += 1;
    if (!(moved >= -TOLERANCE && moved <= WHEEL_STEP + TOLERANCE)) result.jumps.push({ step, moved });
  }
  return result;
}

async function waitForHighlight(page: Page, id: string, query: string): Promise<Shown> {
  const started = Date.now();
  await page.waitForFunction(
    ([highlightName, scrollSelector, target]) => {
      const highlight = CSS.highlights.get(highlightName);
      const range = highlight ? [...highlight][0] : undefined;
      if (!(range instanceof Range) || range.collapsed) return false;
      const start = range.startContainer instanceof Element ? range.startContainer : range.startContainer.parentElement;
      const message = start?.closest<HTMLElement>("[data-chat-search-message]");
      if (!message?.isConnected || message.dataset.chatSearchMessage !== target) return false;
      const scroll = document.querySelector<HTMLElement>(scrollSelector);
      if (!scroll) return false;
      const box = message.getBoundingClientRect();
      const view = scroll.getBoundingClientRect();
      return box.bottom > view.top && box.top < view.bottom;
    },
    [CURRENT_HIGHLIGHT, SCROLL, id] as const,
    { timeout: WAIT_MS },
  );
  const waitedMs = Date.now() - started;
  const shown = await page.evaluate(
    ([highlightName, scrollSelector, target]) => {
      const scroll = document.querySelector<HTMLElement>(scrollSelector);
      const message = document.querySelector<HTMLElement>(`[data-chat-search-message="${target}"]`);
      if (!scroll || !message) throw new Error("The message is gone.");
      const box = message.getBoundingClientRect();
      const view = scroll.getBoundingClientRect();
      return {
        text: [...(CSS.highlights.get(highlightName) ?? [])].map((range) => range.toString()).join(" "),
        rowsInPage: scroll.querySelectorAll("[data-chat-search-message]").length,
        centreOffset: Math.round((box.top + box.bottom) / 2 - (view.top + view.bottom) / 2),
      };
    },
    [CURRENT_HIGHLIGHT, SCROLL, id] as const,
  );
  assert.equal(shown.text.toLocaleLowerCase(), query.toLocaleLowerCase(), `The highlight of ${id} has the wrong text.`);
  return { messageId: id, query, waitedMs, rowsInPage: shown.rowsInPage, centreOffset: shown.centreOffset };
}

async function openSearch(page: Page, query: string): Promise<void> {
  await page.keyboard.press("ControlOrMeta+KeyF");
  const input = page.locator(SEARCH_INPUT);
  await input.waitFor();
  await input.fill(query);
}

async function closeSearch(page: Page): Promise<number> {
  await page.locator(SEARCH_INPUT).press("Escape");
  await page.locator(SEARCH_INPUT).waitFor({ state: "detached" });
  return page.evaluate((highlightName) => CSS.highlights.get(highlightName)?.size ?? 0, CURRENT_HIGHLIGHT);
}

async function jumpToLatest(page: Page): Promise<number> {
  const button = page.locator(".scroll-to-latest-button");
  if (await button.isVisible()) await button.click();
  else await page.mouse.wheel(0, 1_000_000);
  await page.waitForFunction(
    (scrollSelector) => {
      const scroll = document.querySelector<HTMLElement>(scrollSelector);
      return scroll !== null && scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight <= 80;
    },
    SCROLL,
    { timeout: WAIT_MS },
  );
  return distanceFromBottom(page);
}

async function openStory(page: Page, id: string): Promise<void> {
  await page.goto(`${storybook}/iframe.html?id=${id}&viewMode=story`);
  await page.locator(`${SCROLL} [data-index]`).first().waitFor();
  const box = await page.locator(SCROLL).boundingBox();
  assert.ok(box, `${id}: the conversation has no box.`);
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
}

function anchorTop(page: Page, id: string): Promise<number | undefined> {
  return page.evaluate(
    (target) =>
      document.querySelector<HTMLElement>(`[data-chat-search-message="${target}"]`)?.getBoundingClientRect().top,
    id,
  );
}

async function checkStreaming(page: Page, result: StreamingResult): Promise<void> {
  await openStory(page, STREAMING_STORY);
  await waitForGrowth(page);
  result.openAtLatest = await distanceFromBottom(page);
  assert.ok(result.openAtLatest <= 80, "streaming: the chat does not open at the latest message.");
  await waitForGrowth(page);
  result.follows = await distanceFromBottom(page);
  assert.ok(result.follows <= 80, "streaming: the chat does not follow the reply at the end.");

  const from =
    (await page.evaluate((scrollSelector) => document.querySelector(scrollSelector)?.scrollTop, SCROLL)) ?? 0;
  await page.mouse.wheel(0, -200);
  await page.waitForFunction(
    ([scrollSelector, top]) => (document.querySelector(scrollSelector)?.scrollTop ?? top) < top - 100,
    [SCROLL, from] as const,
    { timeout: WAIT_MS },
  );
  const held = await page.evaluate((scrollSelector) => {
    const scroll = document.querySelector<HTMLElement>(scrollSelector);
    if (!scroll) return undefined;
    const view = scroll.getBoundingClientRect();
    return [...scroll.querySelectorAll<HTMLElement>("[data-chat-search-message]")].find((row) => {
      const box = row.getBoundingClientRect();
      return box.top > view.top && box.bottom < view.bottom;
    })?.dataset.chatSearchMessage;
  }, SCROLL);
  assert.ok(held, "streaming: no row is in view after the scroll up.");
  const before = await anchorTop(page, held);
  await phase(page, "streaming: growth while the reader is up", () => waitForGrowth(page));
  const after = await anchorTop(page, held);
  result.anchorMovedWhileGrowing = Math.round((after ?? Number.NaN) - (before ?? Number.NaN));
  assert.ok(
    Math.abs(result.anchorMovedWhileGrowing) <= TOLERANCE,
    "streaming: the content moved while the reader was up in the chat.",
  );

  result.scrollUp = await phase(page, "streaming: scroll up", () => scrollUp(page));
  assert.ok(result.scrollUp.steps >= 5, "streaming: the chat did not scroll up.");
  assert.equal(result.scrollUp.jumps.length, 0, "streaming: the content jumped while it scrolled up.");

  result.followsAfterLatest = await phase(page, "streaming: jump to latest", () => jumpToLatest(page));
  await waitForGrowth(page);
  result.followsAfterLatest = await distanceFromBottom(page);
  assert.ok(result.followsAfterLatest <= 80, "streaming: the chat does not follow the reply after the jump.");
}

async function pageState(page: Page) {
  return page.evaluate(
    ([scrollSelector, highlightName, inputSelector]) => {
      const scroll = document.querySelector<HTMLElement>(scrollSelector);
      const rows = [...(scroll?.querySelectorAll<HTMLElement>("[data-chat-search-message]") ?? [])];
      return {
        distanceFromBottom: scroll ? Math.round(scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight) : null,
        scrollTop: scroll ? Math.round(scroll.scrollTop) : null,
        query: document.querySelector<HTMLInputElement>(inputSelector)?.value ?? null,
        position: document.querySelector(".chat-search-position")?.textContent ?? null,
        highlight: [...(CSS.highlights.get(highlightName) ?? [])].map((range) => range.toString()),
        rows: [rows[0]?.dataset.chatSearchMessage, rows.at(-1)?.dataset.chatSearchMessage, rows.length],
        latestButton: document.querySelector(".scroll-to-latest-button") !== null,
      };
    },
    [SCROLL, CURRENT_HIGHLIGHT, SEARCH_INPUT] as const,
  );
}

async function phase<T>(page: Page, name: string, run: () => Promise<T>): Promise<T> {
  try {
    return await run();
  } catch (cause) {
    const message = cause instanceof Error ? (cause.message.split("\n")[0] ?? "") : String(cause);
    const state = await pageState(page).catch(() => undefined);
    throw new Error(`${name}: ${message} ${JSON.stringify(state)}`);
  }
}

async function checkStory(page: Page, story: StoryCase, result: StoryResult): Promise<void> {
  await openStory(page, story.id);
  await phase(page, "open at the latest message", () =>
    page.waitForFunction(
      ([scrollSelector, tolerance]) => {
        const scroll = document.querySelector<HTMLElement>(scrollSelector);
        return scroll !== null && scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight <= tolerance;
      },
      [SCROLL, TOLERANCE] as const,
      { timeout: WAIT_MS },
    ),
  );
  result.openAtLatest = await distanceFromBottom(page);
  assert.ok(result.openAtLatest <= TOLERANCE, `${story.id}: the chat does not open at the latest message.`);

  result.scrollUp = await phase(page, "scroll up", () => scrollUp(page));
  assert.ok(result.scrollUp.steps >= 5, `${story.id}: the chat did not scroll up.`);
  assert.equal(result.scrollUp.jumps.length, 0, `${story.id}: the content jumped while it scrolled up.`);
  await phase(page, "jump to latest after the scroll up", () => jumpToLatest(page));

  const last = story.length - 1;
  const middle = Math.floor(story.length / 4) * 2 + 1;
  result.search = [];
  for (const step of [1, middle, last]) {
    await phase(page, `open the search for ${stepQuery(step)}`, () => openSearch(page, stepQuery(step)));
    result.search.push(
      await phase(page, `highlight of ${messageId(step)}`, () =>
        waitForHighlight(page, messageId(step), stepQuery(step)),
      ),
    );
    await phase(page, "close the search", () => closeSearch(page));
    await phase(page, `jump to latest after ${messageId(step)}`, () => jumpToLatest(page));
  }

  const query = "release plan";
  await openSearch(page, query);
  result.steps = [
    {
      key: "open",
      ...(await phase(page, `first result ${messageId(last)}`, () => waitForHighlight(page, messageId(last), query))),
    },
  ];
  const plan: Array<[string, number]> = [
    ["Shift+Enter", 1],
    ["Shift+Enter", 3],
    ["Enter", 1],
    ["Enter", last],
    ["Enter", last - 2],
    ["ControlOrMeta+Shift+KeyG", last],
    ["ControlOrMeta+Shift+KeyG", 1],
  ];
  for (const [key, step] of plan) {
    await page.locator(SEARCH_INPUT).press(key);
    result.steps.push({
      key,
      ...(await phase(page, `${key} to ${messageId(step)}`, () => waitForHighlight(page, messageId(step), query))),
    });
  }

  await page.mouse.wheel(0, 1_000_000);
  await page.waitForFunction(
    ([scrollSelector, id]) => {
      const scroll = document.querySelector<HTMLElement>(scrollSelector);
      const row = document.querySelector<HTMLElement>(`[data-chat-search-message="${id}"]`);
      if (!scroll || scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight > 80) return false;
      return !row || row.getBoundingClientRect().bottom < scroll.getBoundingClientRect().top;
    },
    [SCROLL, messageId(1)] as const,
  );
  await page.mouse.wheel(0, -1_000_000);
  await page.waitForFunction((scrollSelector) => document.querySelector(scrollSelector)?.scrollTop === 0, SCROLL);
  const before = await page.evaluate(
    (scrollSelector) => document.querySelector(scrollSelector)?.scrollTop ?? 0,
    SCROLL,
  );
  const shownAgain = await phase(page, "highlight after the row is drawn again", () =>
    waitForHighlight(page, messageId(1), query),
  );
  const after = await page.evaluate((scrollSelector) => document.querySelector(scrollSelector)?.scrollTop ?? 0, SCROLL);
  result.shownAgain = { ...shownAgain, scrollTopMoved: after - before };
  assert.ok(
    Math.abs(result.shownAgain.scrollTopMoved) <= TOLERANCE,
    `${story.id}: the chat moved when the highlight came back.`,
  );
  await page.screenshot({ path: resolve(OUT, `${story.id.replace("conversation-", "")}.png`) });

  result.closedHighlights = await closeSearch(page);
  assert.equal(result.closedHighlights, 0, `${story.id}: the highlight stays after the search closes.`);

  result.followsAfterLatest = await phase(page, "jump to latest at the end", () => jumpToLatest(page));
}

mkdirSync(OUT, { recursive: true });
const browser = await chromium.launch({ channel, args: ["--disable-smooth-scrolling"] });
try {
  const page = await browser.newPage({ viewport: { width: 1200, height: 860 } });
  page.on("pageerror", (error) => report.pageErrors.push(error.message));
  for (const story of STORIES.filter((candidate) => !lengths || lengths.includes(candidate.length))) {
    const result: StoryResult = {};
    report.stories[story.id] = result;
    try {
      await checkStory(page, story, result);
    } catch (cause) {
      result.error = cause instanceof Error ? cause.message : String(cause);
    }
  }
  try {
    await checkStreaming(page, report.streaming);
  } catch (cause) {
    report.streaming.error = cause instanceof Error ? cause.message : String(cause);
  }
  const failures = [...Object.values(report.stories), report.streaming].flatMap((result) =>
    result.error ? [result.error] : [],
  );
  report.passed = failures.length === 0;
  assert.equal(failures.length, 0, failures.join("\n"));
} finally {
  writeFileSync(resolve(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  process.stdout.write(`${JSON.stringify(report)}\n`);
  await browser.close();
}
