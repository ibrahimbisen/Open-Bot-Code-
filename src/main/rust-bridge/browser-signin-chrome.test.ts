// Real host binary + test Chrome (Chrome for Testing, never the user's browser): HTTP sign-in of a hosted page (Basic, with a
// local server) and the cookies and local storage of a sign-in window. Skipped when the host binary or the test Chrome is missing.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { hostedSignInPrompt, importHostedSignIn } from "../../backend/browser-rust-signin";
import { type BrowserHostEvent, RustBrowserHost, resolveBrowserHostBinary } from "./browser";

const target = process.env.CARGO_TARGET_DIR ?? "";
const binary = resolveBrowserHostBinary({ CARGO_TARGET_DIR: target });
const chromeRoot = join(
  process.env.CB_BROWSER_ROOT ??
    join(process.env.HOME ?? process.env.USERPROFILE ?? "", "Developer", "browser-test-root"),
  "chrome",
);
const built = target !== "" && existsSync(join(target, "debug", "codebot-browser-host"));
const hasChrome = existsSync(join(chromeRoot, "158.0.8127.107"));

const PASSWORD = "test-password-123";
const SIGNED_IN = `Basic ${Buffer.from(`ann:${PASSWORD}`).toString("base64")}`;

let cleanup: (() => Promise<void>) | undefined;
afterEach(async () => {
  const run = cleanup;
  cleanup = undefined;
  await run?.();
});

async function setup() {
  const dir = mkdtempSync(join(tmpdir(), "cb-browser-test-signin-"));
  const server = createServer((request, response) => {
    response.setHeader("content-type", "text/html");
    if (request.url === "/private" && request.headers.authorization !== SIGNED_IN) {
      response.writeHead(401, { "www-authenticate": 'Basic realm="vault"' });
      response.end("<title>denied</title>please sign in");
      return;
    }
    response.end(
      `<title>${request.url === "/private" ? "inside" : "open"}</title>cookie: ${request.headers.cookie ?? ""}`,
    );
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  const base = `http://127.0.0.1:${address && typeof address === "object" ? address.port : 0}`;
  process.env.CODEBOT_BROWSER_TESTS = "1";
  const host = new RustBrowserHost(binary);
  const events: BrowserHostEvent[] = [];
  const stderr: string[] = [];
  host.onEvent((event) => events.push(event));
  host.onStderr((text) => stderr.push(text));
  await host.launch({
    profile: join(dir, "profile"),
    chromeRoot,
    headless: true,
    downloadDir: join(dir, "downloads"),
    siteSignIn: true,
  });
  const { tabId } = await host.openTab("about:blank");
  cleanup = async () => {
    await host.closeBrowser().catch(() => undefined);
    host.close();
    server.close();
    rmSync(dir, { recursive: true, force: true });
  };
  return { host, tabId, base, events, stderr };
}

async function nextSignIn(events: BrowserHostEvent[], seen: number, waitMs = 10_000) {
  const end = Date.now() + waitMs;
  while (Date.now() < end) {
    const found = events.filter((event) => event.kind === "tab.httpSignIn");
    if (found.length > seen) return found[seen];
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  return undefined;
}

describe.skipIf(!built || !hasChrome)("sign-in of a hosted page against the real host", () => {
  it("asks once, signs in with the answer, reports a refusal, and never lets the password reach the host's log", async () => {
    const { host, tabId, base, events, stderr } = await setup();
    await host.navigate(tabId, `${base}/private`, "load", 20_000);
    expect((await host.location(tabId)).title).toBe("denied");
    const first = await nextSignIn(events, 0);
    expect(first).toMatchObject({
      tabId,
      url: `${base}/private`,
      origin: base,
      scheme: "basic",
      realm: "vault",
      refused: false,
    });
    // Over http nobody is asked (a password must not cross a plain connection); the same challenge on https is asked.
    expect(first?.kind === "tab.httpSignIn" ? hostedSignInPrompt(first, false) : "no event").toBeUndefined();
    const onHttps =
      first?.kind === "tab.httpSignIn" ? { ...first, url: first.url.replace("http:", "https:") } : undefined;
    expect(onHttps && hostedSignInPrompt(onHttps, false)).toEqual({ origin: base, realm: "vault", refused: false });
    // The tab navigated to the site's own page BEFORE the sign-in was reported (the app clears its prompt on navigation).
    const order = events
      .filter((event) => event.kind === "tab.navigated" || event.kind === "tab.httpSignIn")
      .map((event) => event.kind);
    expect(order.slice(-2)).toEqual(["tab.navigated", "tab.httpSignIn"]);

    // A wrong password: the site asks again for the same request, and the app is told it was refused.
    await host.httpSignInAnswer(tabId, { origin: base, realm: "vault", username: "ann", password: "wrong" });
    await host.reload(tabId);
    const refused = await nextSignIn(events, 1);
    expect(refused).toMatchObject({ refused: true });

    // The right one signs in.
    await host.httpSignInAnswer(tabId, { origin: base, realm: "vault", username: "ann", password: PASSWORD });
    await host.reload(tabId);
    expect((await host.location(tabId)).title).toBe("inside");
    expect(await nextSignIn(events, 2, 800)).toBeUndefined();
    expect(stderr.join("")).not.toContain(PASSWORD);
  }, 60_000);

  it("sets the cookies and local storage of a sign-in window, only those that fit the page", async () => {
    const { host, tabId, base } = await setup();
    await host.navigate(tabId, `${base}/open`, "load", 20_000);
    const page = new URL(base);
    const cookie = (domain: string, name: string, httpOnly: boolean) => ({
      name,
      value: `v-${name}`,
      domain,
      path: "/",
      secure: false,
      httpOnly,
      sameSite: "lax" as const,
      expirationDate: null,
    });
    const counts = await importHostedSignIn(
      host,
      tabId,
      page,
      [
        cookie("127.0.0.1", "seen", false),
        cookie("127.0.0.1", "hidden", true),
        cookie("elsewhere.test", "other", false),
      ],
      { origin: page.origin, entries: [{ name: "token", value: "abc" }] },
      5_000,
    );
    expect(counts).toEqual({ cookies: 2, storage: 1 });
    expect((await host.evaluate(tabId, "localStorage.getItem('token')")).value).toBe("abc");
    await host.navigate(tabId, `${base}/open`, "load", 20_000);
    const body = String((await host.evaluate(tabId, "document.body.textContent")).value);
    expect(body).toContain("seen=v-seen");
    expect(body).toContain("hidden=v-hidden");
    expect(body).not.toContain("other=");
    expect(String((await host.evaluate(tabId, "document.cookie")).value)).not.toContain("hidden");
  }, 60_000);
});
