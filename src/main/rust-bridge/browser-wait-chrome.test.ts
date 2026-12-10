// `waitFor` of a hosted tab while the page navigates to another site (the page changes process): the wait must not fail
// with Chrome's transient "Not attached to an active page". Real host and test Chrome, local pages only.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { RustBrowserHost, resolveBrowserHostBinary } from "./browser";

const target = process.env.CARGO_TARGET_DIR ?? "";
const binary = resolveBrowserHostBinary({ CARGO_TARGET_DIR: target });
const chromeRoot = join(
  process.env.CB_BROWSER_ROOT ??
    join(process.env.HOME ?? process.env.USERPROFILE ?? "", "Developer", "browser-test-root"),
  "chrome",
);
const built = target !== "" && existsSync(join(target, "debug", "codebot-browser-host"));
const hasChrome = existsSync(join(chromeRoot, "158.0.8127.107"));

let cleanup: (() => Promise<void>) | undefined;
afterEach(async () => {
  const run = cleanup;
  cleanup = undefined;
  await run?.();
});

describe.skipIf(!built || !hasChrome)("waits of a hosted tab while it navigates between sites", () => {
  it("never fails with a transient detach error, 12 cross-site navigations in a row", async () => {
    const dir = mkdtempSync(join(tmpdir(), "cb-browser-test-wait-"));
    const server: Server = createServer((request, response) => {
      response.writeHead(200, { "content-type": "text/html" });
      const n = (request.url ?? "/").replace(/\D/gu, "") || "0";
      // A little delay so the wait starts before the new document commits.
      setTimeout(() => response.end(`<!doctype html><title>page ${n}</title><p>page-marker-${n}</p>`), 30);
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const address = server.address();
    const port = address && typeof address === "object" ? address.port : 0;
    process.env.CODEBOT_BROWSER_TESTS = "1";
    const host = new RustBrowserHost(binary);
    await host.launch({ profile: join(dir, "profile"), chromeRoot, headless: true });
    cleanup = async () => {
      await host.closeBrowser().catch(() => undefined);
      host.close();
      server.close();
      rmSync(dir, { recursive: true, force: true });
    };
    const { tabId } = await host.openTab("about:blank");
    const failures: string[] = [];
    for (let round = 1; round <= 12; round++) {
      // Two names for the same server are two sites: every round swaps the page's process.
      const name = round % 2 === 0 ? "127.0.0.1" : "localhost";
      const url = `http://${name}:${port}/${round}`;
      const navigation = host
        .navigate(tabId, url, "load", 15_000)
        .catch((error: unknown) => failures.push(String(error)));
      await host
        .waitFor(tabId, { text: `page-marker-${round}` }, 10_000)
        .catch((error: unknown) => failures.push(`waitFor ${round}: ${String(error)}`));
      await host
        .waitFor(tabId, { url: `/${round}`, state: "load" }, 10_000)
        .catch((error: unknown) => failures.push(`waitFor url ${round}: ${String(error)}`));
      await navigation;
    }
    // The page starts its own navigation (a form submit does the same) while the wait reads the document state.
    for (let round = 21; round <= 40; round++) {
      const url = `http://127.0.0.1:${port}/${round}`;
      await host.evaluate(tabId, `setTimeout(() => { location.href = ${JSON.stringify(url)}; }, 20); 0`);
      await host
        .waitFor(tabId, { url: `/${round}`, state: "load" }, 10_000)
        .catch((error: unknown) => failures.push(`waitFor state ${round}: ${String(error)}`));
    }
    expect(failures).toEqual([]);
  }, 120_000);
});
