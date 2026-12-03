import { mkdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { chromium } from "playwright-core";

const OUT = resolve(import.meta.dirname, "../.codebot-build/hold-option-steer-e2e");
const storybook = process.argv.find((arg) => arg.startsWith("--storybook="))?.slice("--storybook=".length);
if (!storybook) throw new Error("Pass --storybook=<url> with the URL that `bun run storybook` reports.");

interface Check {
  name: string;
  passed: boolean;
  detail?: string;
}

const checks: Check[] = [];

function check(name: string, passed: boolean, detail?: string): void {
  checks.push({ name, passed, ...(detail ? { detail } : {}) });
  process.stdout.write(`${passed ? "ok  " : "FAIL"} ${name}${detail ? ` (${detail})` : ""}\n`);
}

mkdirSync(OUT, { recursive: true });
const browser = await chromium.launch();
try {
  const page = await browser.newPage({ viewport: { width: 1100, height: 900 } });
  const pageErrors: string[] = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  const editor = page.locator(".composer-editor-surface").first();
  const rows = page.locator(".agent-queue-item:not(.agent-queue-item-removing)");
  const highlighted = page.locator(".agent-queue-item-steer-next");
  const highlightIs = async (id: string | null) => {
    const deadline = Date.now() + 5_000;
    for (;;) {
      const ids = await highlighted.evaluateAll((items) =>
        items.map((item) => (item instanceof HTMLElement ? item.dataset.queueDeliveryId : undefined)),
      );
      if (id === null ? ids.length === 0 : ids.length === 1 && ids[0] === id) return true;
      if (Date.now() > deadline) return false;
      await page.evaluate(() => new Promise((done) => requestAnimationFrame(done)));
    }
  };
  const open = async (story: string) => {
    await page.goto(`${storybook}/iframe.html?id=conversation-conversation--${story}&viewMode=story`, {
      timeout: 180_000,
    });
    await rows.first().waitFor({ timeout: 180_000 });
    await editor.click();
  };
  const shot = (name: string) => page.screenshot({ path: resolve(OUT, `${name}.png`) });

  await open("seven-queued-messages");
  check("nothing is highlighted before the hold", await highlightIs(null));
  await page.keyboard.down("Alt");
  check("the hold highlights the first message", await highlightIs("queued-1"));
  const announced = await page.locator(".agent-queue-panel > .sr-only[role=status]").textContent();
  check("a screen reader hears the message", announced?.includes("Press Enter to steer") ?? false, announced ?? "");
  await shot("hold-1");
  await page.keyboard.press("Enter");
  check("Enter steers it and highlights the next", await highlightIs("queued-2"));
  await rows.nth(5).waitFor();
  check("the steered message left the queue", (await rows.count()) === 6, String(await rows.count()));
  await shot("hold-2");
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  check("window blur clears the highlight", await highlightIs(null));
  await page.keyboard.up("Alt");
  await page.keyboard.down("Alt");
  check("the next hold shows it again", await highlightIs("queued-2"));
  await page.keyboard.up("Alt");
  check("the release clears the highlight", await highlightIs(null));

  await page.keyboard.type("hello");
  await page.keyboard.down("Alt");
  check("a message box with text shows no highlight", await highlightIs(null));
  await page.keyboard.up("Alt");
  for (let index = 0; index < 5; index += 1) await page.keyboard.press("Backspace");
  await page.keyboard.down("Alt");
  check("an empty message box shows it again", await highlightIs("queued-2"));
  await page.keyboard.down("Shift");
  check("another modifier clears the highlight", await highlightIs(null));
  await page.keyboard.up("Shift");
  await page.keyboard.up("Alt");

  await page.evaluate(() => {
    const active = document.activeElement;
    if (active instanceof HTMLElement) active.blur();
  });
  await page.keyboard.down("Alt");
  check("the hold works when nothing has focus", await highlightIs("queued-2"));
  for (let index = 2; index <= 7; index += 1) {
    await page.keyboard.press("Enter");
    const next = index < 7 ? `queued-${index + 1}` : null;
    check(`Enter moves the highlight to ${next ?? "none"}`, await highlightIs(next));
  }
  await page.keyboard.press("Enter");
  check("one more Enter adds no text", (await editor.innerText()).trim() === "");
  await page.keyboard.up("Alt");

  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await open("three-queued-messages");
  await page.keyboard.down("Alt");
  check("the hold highlights with reduced motion", await highlightIs("queued-1"));
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  check("a message that does not steer stays first", await highlightIs("queued-1"));
  check("and stays in the queue", (await rows.count()) === 3);
  await shot("hold-kept");
  await page.keyboard.up("Alt");

  await open("queue-with-send-now");
  await rows.first().getByRole("button", { name: "Stop the agent and send queued message 1 now" }).waitFor();
  await page.keyboard.down("Alt");
  check("a queue with Send now shows no highlight", await highlightIs(null));
  await page.keyboard.up("Alt");
  check("the page has no errors", pageErrors.length === 0, pageErrors.join("; "));
} finally {
  await browser.close();
  const passed = checks.length > 0 && checks.every((entry) => entry.passed);
  writeFileSync(resolve(OUT, "report.json"), `${JSON.stringify({ passed, checks }, null, 2)}\n`);
  if (!passed) process.exitCode = 1;
}
