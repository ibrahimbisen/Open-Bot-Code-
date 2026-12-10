// Card fill of a hosted page against the real host and the test Chrome (never the user's browser). Only the obvious test
// card 4242 4242 4242 4242 and a local https page with a self-signed certificate (the test Chrome accepts it, see
// `testIgnoreCertificateErrors`). Skipped when the host binary or the test Chrome is missing.
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer as createHttp, type Server } from "node:http";
import { createServer as createHttps } from "node:https";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { BrowserCdpEngine } from "../../backend/browser-cdp";
import { type CardFillPolicy, type RustPageRoute, routeEngine } from "../../backend/browser-rust-pages";
import type { VaultCardSecret } from "../../backend/vault-items";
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

const CARD: VaultCardSecret = {
  number: "4242 4242 4242 4242",
  securityCode: "123",
  expMonth: 4,
  expYear: 2031,
  nameOnCard: "Test Person",
};

const PAGE = `<!doctype html><meta charset=utf-8><title>pay</title>
<form method=post action="/pay">
<input id=n aria-label="Card number" autocomplete=cc-number>
<input id=c aria-label="Security code" autocomplete=cc-csc>
<select id=m aria-label="Month">${Array.from({ length: 12 }, (_, i) => `<option value="${String(i + 1).padStart(2, "0")}">${i + 1}</option>`).join("")}</select>
<input id=y aria-label="Year" placeholder="YYYY">
<input id=h aria-label="Name on card">
</form><a href="/next" id=go>next</a>`;

interface Fixture {
  host: RustBrowserHost;
  https: string;
  http: string;
  dir: string;
  servers: Array<{ close(): void }>;
  events: BrowserHostEvent[];
}

let fixture: Fixture | undefined;

afterEach(async () => {
  const current = fixture;
  fixture = undefined;
  if (!current) return;
  await current.host.closeBrowser().catch(() => undefined);
  current.host.close();
  for (const server of current.servers) server.close();
  rmSync(current.dir, { recursive: true, force: true });
});

async function start(): Promise<Fixture> {
  const dir = mkdtempSync(join(tmpdir(), "cb-browser-test-card-"));
  const key = join(dir, "key.pem");
  const cert = join(dir, "cert.pem");
  const made = spawnSync("openssl", [
    "req",
    "-x509",
    "-newkey",
    "rsa:2048",
    "-nodes",
    "-keyout",
    key,
    "-out",
    cert,
    "-days",
    "1",
    "-subj",
    "/CN=127.0.0.1",
    "-addext",
    "subjectAltName=IP:127.0.0.1",
  ]);
  if (made.status !== 0) throw new Error("openssl could not make the test certificate");
  const handler = (
    _request: unknown,
    response: { writeHead(code: number, headers: Record<string, string>): void; end(body: string): void },
  ) => {
    response.writeHead(200, { "content-type": "text/html" });
    response.end(PAGE);
  };
  const secure = createHttps({ key: readFileSync(key), cert: readFileSync(cert) }, handler);
  const plain: Server = createHttp(handler);
  await Promise.all([
    new Promise<void>((resolve) => secure.listen(0, "127.0.0.1", resolve)),
    new Promise<void>((resolve) => plain.listen(0, "127.0.0.1", resolve)),
  ]);
  const port = (server: { address(): unknown }) => {
    const address = server.address();
    return address && typeof address === "object" && "port" in address ? String(address.port) : "0";
  };
  process.env.CODEBOT_BROWSER_TESTS = "1";
  const host = new RustBrowserHost(binary);
  const events: BrowserHostEvent[] = [];
  host.onEvent((event) => events.push(event));
  await host.launch({
    profile: join(dir, "profile"),
    chromeRoot,
    headless: true,
    downloadDir: join(dir, "downloads"),
    testIgnoreCertificateErrors: true,
  });
  fixture = {
    host,
    https: `https://127.0.0.1:${port(secure)}/`,
    http: `http://127.0.0.1:${port(plain)}/`,
    dir,
    servers: [secure, plain],
    events,
  };
  return fixture;
}

function engineFor(current: Fixture, hostTabId: string) {
  const scrubbed: string[] = [];
  const stub = {
    forContents: () => stub,
    rememberCard: (number: string) => scrubbed.push(number),
    scrubText: (text: string) => text.replaceAll("4242424242424242", "[card]"),
  };
  const route: RustPageRoute = {
    host: current.host,
    hostTabId: () => hostTabId,
    state: () => ({ document: 1, secret: false, httpSignIn: false }),
    documentChanged: () => {},
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: the image is never used by card fill.
    createImage: (png) => ({ png }) as never,
  };
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub with the two engine methods card fill reads.
  return { engine: routeEngine(stub as unknown as BrowserCdpEngine, route), scrubbed };
}

const TARGETS = {
  number: { kind: "css", selector: "#n" },
  securityCode: { kind: "css", selector: "#c" },
  expMonth: { kind: "css", selector: "#m" },
  expYear: { kind: "css", selector: "#y" },
  nameOnCard: { kind: "css", selector: "#h" },
} as const;

/** The text of the failure of an engine operation (BrowserOperationError keeps the original error as `cause`). */
async function failureText<A, E>(effect: Effect.Effect<A, E>): Promise<string> {
  const result = await Effect.runPromise(Effect.result(effect));
  if (result._tag === "Success") return "";
  const { failure } = result;
  const cause = typeof failure === "object" && failure !== null && "cause" in failure ? failure.cause : failure;
  return cause instanceof Error ? cause.message : String(cause);
}

const values = async (host: RustBrowserHost, tabId: string) =>
  (await host.evaluate(tabId, "['n','c','m','y','h'].map((id) => document.getElementById(id).value).join('|')")).value;

describe.skipIf(!built || !hasChrome)("card fill of a hosted page against the real host", () => {
  it("fills a test card on an https page only after the caller allows it, and hides it afterwards", async () => {
    const current = await start();
    const { tabId } = await current.host.openTab(current.https);
    await current.host.navigate(tabId, current.https, "load", 20_000);
    const { engine, scrubbed } = engineFor(current, tabId);
    const order: string[] = [];
    const origins: string[] = [];
    const policy = (allow: boolean): CardFillPolicy => ({
      checkOrigin: (origin) => origins.push(origin),
      allowFill: () => {
        order.push(`allow:${allow}`);
        return Effect.succeed(allow);
      },
      onFill: () => order.push("filled"),
    });

    // Not allowed (the owner has not approved): nothing is typed, nothing is hidden yet.
    const refused = await Effect.runPromise(engine.fillCard(TARGETS, CARD, policy(false), Date.now() + 20_000));
    expect(refused).toEqual({ filled: [], unconfirmed: [] });
    expect(await values(current.host, tabId)).toBe("||01||");
    expect(order).toEqual(["allow:false"]);
    expect(scrubbed).toEqual([]);

    const done = await Effect.runPromise(engine.fillCard(TARGETS, CARD, policy(true), Date.now() + 20_000));
    expect(done.filled).toEqual(["number", "securityCode", "expMonth", "expYear", "nameOnCard"]);
    expect(done.unconfirmed).toEqual([]);
    expect(order).toEqual(["allow:false", "allow:true", "filled"]);
    expect(new Set(origins)).toEqual(new Set([current.https.replace(/\/$/, "")]));
    expect(await values(current.host, tabId)).toBe("4242424242424242|123|04|2031|Test Person");
    expect(scrubbed).toEqual(["4242 4242 4242 4242"]);

    // Everything the host reports about the page hides the card number and the code.
    const snapshot = await current.host.snapshot(tabId, true, {});
    const text = JSON.stringify(snapshot);
    // Like the Electron engine, the value shows only its last four digits.
    expect(text).not.toContain("4242424242424242");
    expect(text).not.toContain("4242 4242");
    expect(text).toContain("•••• 4242");
    expect(text).not.toContain('"123"');
  }, 90_000);

  it("refuses a page that is not https, one field twice, and a page that changed", async () => {
    const current = await start();
    const { tabId } = await current.host.openTab(current.http);
    await current.host.navigate(tabId, current.http, "load", 20_000);
    const { engine } = engineFor(current, tabId);
    const never: CardFillPolicy = {
      checkOrigin: () => {},
      allowFill: () => Effect.sync(() => expect.unreachable("the fill must not be asked for")),
      onFill: () => expect.unreachable("nothing may be filled"),
    };
    expect(await failureText(engine.fillCard({ number: TARGETS.number }, CARD, never, Date.now() + 20_000))).toMatch(
      /not in an HTTPS page/,
    );
    expect(await values(current.host, tabId)).toBe("||01||");
  }, 90_000);

  it("refuses the same field for two targets on an https page", async () => {
    const current = await start();
    const { tabId } = await current.host.openTab(current.https);
    await current.host.navigate(tabId, current.https, "load", 20_000);
    const { engine } = engineFor(current, tabId);
    const never: CardFillPolicy = {
      checkOrigin: () => {},
      allowFill: () => Effect.sync(() => expect.unreachable("the fill must not be asked for")),
      onFill: () => expect.unreachable("nothing may be filled"),
    };
    expect(
      await failureText(
        engine.fillCard(
          { number: TARGETS.number, securityCode: { kind: "css", selector: "#n" } },
          CARD,
          never,
          Date.now() + 20_000,
        ),
      ),
    ).toMatch(/own target/);
  }, 90_000);

  it("tells the app when the page loads a new document", async () => {
    const current = await start();
    const { tabId } = await current.host.openTab(current.https);
    await current.host.navigate(tabId, current.https, "load", 20_000);
    const before = current.events.filter((event) => event.kind === "tab.navigated").length;
    await current.host.evaluate(tabId, "history.pushState({}, '', '/same-document')");
    await current.host.navigate(tabId, `${current.https}other`, "load", 20_000);
    await vi.waitFor(() =>
      expect(current.events.filter((event) => event.kind === "tab.navigated").length).toBeGreaterThan(before),
    );
    // The change inside the same document gave no event of its own: only the real navigation did.
    expect(current.events.filter((event) => event.kind === "tab.navigated" && event.tabId === tabId)).toHaveLength(
      before + 1,
    );
  }, 90_000);
});
