import assert from "node:assert/strict";
import { type ChildProcess, spawn } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { resolve } from "node:path";
import { createCodeBotLogger } from "@codebot/logging";
import { type Browser, chromium } from "playwright-core";

const logger = createCodeBotLogger("site-locales-e2e");

const ROOT = resolve(import.meta.dirname, "..");
const OUT = resolve(ROOT, ".codebot-build/site-locales");
const option = (name: string) => process.argv.find((arg) => arg.startsWith(`--${name}=`))?.slice(name.length + 3);
const browserExecutable = option("browser-executable");
const givenOrigin = option("origin");

const FORMER_LOCALES = ["ar", "de", "es", "fr", "he", "it", "ja", "ko", "nl", "pl", "pt", "ru", "tr", "zh"] as const;
const PAGES = ["/", "/teams", "/pricing", "/contact"] as const;
const SCREENSHOTS = [
  { path: "/ar", file: "ar-home.png" },
  { path: "/he/teams", file: "he-teams.png" },
  { path: "/ja/pricing", file: "ja-pricing.png" },
] as const;

rmSync(OUT, { recursive: true, force: true });
mkdirSync(OUT, { recursive: true });

const freePort = () =>
  new Promise<number>((done, fail) => {
    const server = createServer();
    server.once("error", fail);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      assert.ok(address && typeof address === "object");
      server.close(() => done(address.port));
    });
  });

function waitForSite(child: ChildProcess, address: string): Promise<void> {
  return new Promise((done, fail) => {
    let output = "";
    const read = (chunk: Buffer) => {
      output += chunk.toString();
      if (output.includes(address)) done();
    };
    child.stdout?.on("data", read);
    child.stderr?.on("data", read);
    child.once("exit", () => fail(new Error("The site's development server stopped before it listened.")));
  });
}

function localizedPath(locale: string, page: string): string {
  return page === "/" ? `/${locale}` : `/${locale}${page}`;
}

interface PageHead {
  lang: string;
  dir: string;
  title: string;
  description: string;
  canonical: string;
  alternates: number;
}

async function pageHead(origin: string, path: string, headers: Record<string, string> = {}): Promise<PageHead> {
  const response = await fetch(new URL(path, origin), { headers: { "accept-language": "en", ...headers } });
  assert.equal(response.status, 200, `${path} returned ${response.status}`);
  const html = await response.text();
  const htmlTag = html.match(/<html\b[^>]*>/u)?.[0] ?? "";
  return {
    lang: htmlTag.match(/\blang="([^"]*)"/u)?.[1] ?? "",
    dir: htmlTag.match(/\bdir="([^"]*)"/u)?.[1] ?? "",
    title: html.match(/<title>([^<]*)<\/title>/u)?.[1] ?? "",
    description: html.match(/<meta name="description" content="([^"]*)"/u)?.[1] ?? "",
    canonical: html.match(/<link [^>]*rel="canonical"[^>]*href="([^"]*)"/u)?.[1] ?? "",
    alternates: html.match(/<link [^>]*rel="alternate"[^>]*hreflang=/gu)?.length ?? 0,
  };
}

function assertEnglish(path: string, head: PageHead, english: PageHead) {
  assert.ok(head.lang.startsWith("en"), `${path} has lang="${head.lang}"`);
  assert.equal(head.dir, "ltr", `${path} has dir="${head.dir}"`);
  assert.equal(head.alternates, 0, `${path} has ${head.alternates} hreflang links`);
  assert.equal(head.description, english.description, `${path} does not show the English description`);
  assert.equal(head.canonical, english.canonical, `${path} does not point to the English page`);
}

async function checkPages(origin: string) {
  const results: Record<string, PageHead> = {};
  for (const page of PAGES) {
    const english = await pageHead(origin, page);
    assertEnglish(page, english, english);
    results[page] = english;
    for (const locale of FORMER_LOCALES) {
      const path = localizedPath(locale, page);
      const head = await pageHead(origin, path, { "accept-language": locale, cookie: `codebot_lang=${locale}` });
      assertEnglish(path, head, english);
      results[path] = head;
    }
    const asked = await pageHead(origin, page, { "accept-language": "de-DE,de;q=0.9", cookie: "codebot_lang=ja" });
    assertEnglish(`${page} with a German browser and a Japanese cookie`, asked, english);
  }
  return results;
}

async function checkSitemap(origin: string): Promise<string[]> {
  const response = await fetch(new URL("/sitemap.xml", origin));
  assert.equal(response.status, 200);
  const xml = await response.text();
  const urls = [...xml.matchAll(/<loc>https:\/\/codebot\.example([^<]*)<\/loc>/gu)].map((match) => match[1] ?? "");
  const localized = urls.filter((path) =>
    FORMER_LOCALES.some((locale) => path === `/${locale}` || path.startsWith(`/${locale}/`)),
  );
  assert.deepEqual(localized, [], "The sitemap lists pages in other languages");
  for (const page of PAGES.filter((item) => item !== "/contact"))
    assert.ok(urls.includes(page), `The sitemap does not list ${page}`);
  return urls;
}

async function takeScreenshots(browser: Browser, origin: string) {
  const overflow: Record<string, number> = {};
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, locale: "de-DE" });
  for (const shot of SCREENSHOTS) {
    const page = await context.newPage();
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await page.goto(`${origin}${shot.path}`);
    await page.locator("h1").first().waitFor();
    overflow[shot.path] = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    const languageMenus = await page.locator(".site-language-trigger").count();
    await page.screenshot({ path: resolve(OUT, shot.file) });
    assert.deepEqual(errors, [], `${shot.path} threw page errors`);
    assert.equal(overflow[shot.path], 0, `${shot.path} scrolls sideways`);
    assert.equal(languageMenus, 0, `${shot.path} shows a language menu`);
    await page.close();
  }
  await context.close();
  return overflow;
}

const port = givenOrigin ? 0 : await freePort();
const origin = givenOrigin ?? `http://127.0.0.1:${port}`;
const site = givenOrigin
  ? null
  : spawn(
      process.execPath,
      [
        resolve(ROOT, "scripts/run-development.ts"),
        "api",
        "--host",
        "127.0.0.1",
        "--port",
        String(port),
        "--strictPort",
      ],
      { cwd: ROOT, stdio: ["ignore", "pipe", "pipe"] },
    );
let siteOutput = "";
site?.stdout?.on("data", (chunk: Buffer) => {
  siteOutput += chunk.toString();
});
site?.stderr?.on("data", (chunk: Buffer) => {
  siteOutput += chunk.toString();
});

try {
  if (site) await waitForSite(site, origin);
  const pages = await checkPages(origin);
  const sitemap = await checkSitemap(origin);
  const browser = await chromium.launch(
    browserExecutable ? { executablePath: browserExecutable } : { channel: "chrome" },
  );
  try {
    const sidewaysOverflow = await takeScreenshots(browser, origin);
    const report = {
      ok: true,
      pages,
      sitemap,
      sidewaysOverflow,
      screenshots: SCREENSHOTS.map((shot) => shot.file),
    };
    writeFileSync(resolve(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
    logger.info(`Passed. Report: ${resolve(OUT, "report.json")}`);
  } finally {
    await browser.close();
  }
} catch (error) {
  if (site) writeFileSync(resolve(OUT, "site-output.log"), siteOutput);
  throw error;
} finally {
  if (site) {
    const exited = new Promise<void>((done) => (site.exitCode === null ? site.once("exit", () => done()) : done()));
    site.kill("SIGTERM");
    await exited;
  }
}
