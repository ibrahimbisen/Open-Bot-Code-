// Secure typing (password fill) of a hosted page against the real host and the test Chrome (never the user's browser).
// Only FAKE logins on LOCAL pages served by this test: user "test-user@example.invalid", password "test-password-123".
// The fake password must never appear in a snapshot, an event of the host, the host's error stream or the test output.
// Skipped when the host binary or the test Chrome is missing.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { BrowserCdpEngine } from "../../backend/browser-cdp";
import { type RustPageRoute, routeEngine } from "../../backend/browser-rust-pages";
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

const USER = "test-user@example.invalid";
const PASSWORD = "test-password-123";

const page = (title: string, body: string) => `<!doctype html><meta charset=utf-8><title>${title}</title>${body}`;
const PAGES: Record<string, string> = {
  "/login": page(
    "login",
    `<form method=post action="/welcome">
<input id=u name=user autocomplete=username aria-label=User>
<input id=p name=pw type=password aria-label=Password>
<button id=go type=submit>Sign in</button></form>`,
  ),
  "/welcome": page("welcome", "<h1>Welcome</h1><a href='/login'>again</a>"),
  // A password hidden from view (a two-step form): the saved-login fill writes into it.
  "/hidden": page(
    "hidden",
    `<form method=post action="/welcome">
<input id=u name=user aria-label=User>
<input id=p name=pw type=password style="display:none">
<button id=go type=submit>Continue</button></form>`,
  ),
  // The page copies what is typed into its own text (the secret stays on the page after the field is cleared).
  "/echo": page(
    "echo",
    `<input id=p type=password aria-label=Password><div id=shown></div>
<script>p.addEventListener('input',()=>{shown.textContent='you typed '+p.value})</script>`,
  ),
  // A form that sends its fields in the address.
  "/leak": page(
    "leak",
    `<form method=get action="/search"><input id=p name=pw type=password aria-label=Password>
<button id=go type=submit>Go</button></form>`,
  ),
  "/search": page("search", "<h1>Search</h1>"),
  "/disabled": page("disabled", `<input id=p type=password disabled aria-label=Password><button id=go>Go</button>`),
};

interface Fixture {
  host: RustBrowserHost;
  base: string;
  dir: string;
  server: Server;
  events: BrowserHostEvent[];
  stderr: string[];
  /** Request lines and bodies the server received. */
  requests: string[];
}

let fixture: Fixture | undefined;

afterEach(async () => {
  const current = fixture;
  fixture = undefined;
  if (!current) return;
  await current.host.closeBrowser().catch(() => undefined);
  current.host.close();
  current.server.close();
  rmSync(current.dir, { recursive: true, force: true });
});

async function start(): Promise<Fixture> {
  const dir = mkdtempSync(join(tmpdir(), "cb-browser-test-secret-"));
  const requests: string[] = [];
  const server = createServer((request: IncomingMessage, response: ServerResponse) => {
    const chunks: Buffer[] = [];
    request.on("data", (chunk: Buffer) => chunks.push(chunk));
    request.on("end", () => {
      requests.push(`${request.method} ${request.url} ${Buffer.concat(chunks).toString("utf8")}`);
      const path = (request.url ?? "/").split("?")[0] ?? "/";
      const body = PAGES[path];
      response.writeHead(body ? 200 : 404, { "content-type": "text/html" });
      response.end(body ?? "not found");
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  const port = address && typeof address === "object" ? address.port : 0;
  process.env.CODEBOT_BROWSER_TESTS = "1";
  const host = new RustBrowserHost(binary);
  const events: BrowserHostEvent[] = [];
  const stderr: string[] = [];
  host.onEvent((event) => events.push(event));
  host.onStderr((text) => stderr.push(text));
  await host.launch({ profile: join(dir, "profile"), chromeRoot, headless: true, downloadDir: join(dir, "downloads") });
  fixture = { host, base: `http://127.0.0.1:${port}`, dir, server, events, stderr, requests };
  return fixture;
}

function engineFor(current: Fixture, hostTabId: string) {
  const hidden: string[] = [];
  const stub = {
    forContents: () => stub,
    rememberDocumentSecret: (secret: string, shown: boolean) => hidden.push(`${shown}:${secret.length}`),
    scrubText: (text: string) => text,
  };
  const document = { value: 1 };
  const route: RustPageRoute = {
    host: current.host,
    hostTabId: () => hostTabId,
    state: () => ({ document: document.value, secret: false, httpSignIn: false }),
    documentChanged: () => {
      document.value += 1;
    },
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: the image is never used by secure typing.
    createImage: (png) => ({ png }) as never,
  };
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub with the engine methods secure typing reads.
  return { engine: routeEngine(stub as unknown as BrowserCdpEngine, route), hidden, document };
}

async function open(current: Fixture, path: string) {
  const { tabId } = await current.host.openTab(`${current.base}${path}`);
  await current.host.navigate(tabId, `${current.base}${path}`, "load", 20_000);
  return tabId;
}

async function failureText<A, E>(effect: Effect.Effect<A, E>): Promise<string> {
  const result = await Effect.runPromise(Effect.result(effect));
  if (result._tag === "Success") return "";
  const { failure } = result;
  const cause = typeof failure === "object" && failure !== null && "cause" in failure ? failure.cause : failure;
  return cause instanceof Error ? cause.message : String(cause);
}

/** Everything the app can see of the page and the host, as one string: the fake password must not be in it. */
async function visible(current: Fixture, tabId: string): Promise<string> {
  const snapshot = await current.host.snapshot(tabId, true, {});
  const where = await current.host.location(tabId);
  return JSON.stringify([snapshot, where, current.events, current.stderr]);
}

describe.skipIf(!built || !hasChrome)("secure typing of a hosted page against the real host", () => {
  it("types a fake password, submits with Enter, and the password is in no snapshot, event or log", async () => {
    const current = await start();
    const tabId = await open(current, "/login");
    const { engine } = engineFor(current, tabId);
    const entry = await Effect.runPromise(
      engine.prepareSecret([{ kind: "css", selector: "#p" }], "enter", undefined, true),
    );
    expect(entry.origin).toBe(current.base);
    expect(entry.kinds).toEqual([{ password: true, oneTimeCode: false }]);
    expect(entry.hiddenPasswordFill).toBe(false);
    let sent = 0;
    await Effect.runPromise(entry.enter([PASSWORD], false, () => (sent += 1)));
    expect(sent).toBe(1);
    await vi.waitFor(() => expect(current.requests.some((line) => line.startsWith("POST /welcome"))).toBe(true));
    // The page got the typed password (that is the point), nothing else saw it.
    expect(current.requests.find((line) => line.startsWith("POST /welcome"))).toContain(`pw=${PASSWORD}`);
    await vi.waitFor(async () => expect((await current.host.location(tabId)).url).toBe(`${current.base}/welcome`));
    expect(await visible(current, tabId)).not.toContain(PASSWORD);
  }, 90_000);

  it("types into a field without submitting; the cleanup empties it and the page scan is clean", async () => {
    const current = await start();
    const tabId = await open(current, "/login");
    const { engine } = engineFor(current, tabId);
    const entry = await Effect.runPromise(
      engine.prepareSecret([{ kind: "css", selector: "#p" }], "on_input", undefined, true),
    );
    await Effect.runPromise(entry.enter([PASSWORD], false, () => {}));
    expect((await current.host.evaluate(tabId, "document.getElementById('p').value")).value).toBe(PASSWORD);
    expect(await Effect.runPromise(entry.clear([PASSWORD]))).toBe(true);
    expect((await current.host.evaluate(tabId, "document.getElementById('p').value")).value).toBe("");
    expect(current.requests.filter((line) => line.startsWith("POST"))).toEqual([]);
    expect(await visible(current, tabId)).not.toContain(PASSWORD);
  }, 90_000);

  it("submits with a click on the sign-in button and the saved-login fill writes the hidden password", async () => {
    const current = await start();
    const tabId = await open(current, "/hidden");
    await current.host.type(tabId, USER, { target: { kind: "css", selector: "#u" } });
    const { engine } = engineFor(current, tabId);
    const entry = await Effect.runPromise(
      engine.prepareSecret([{ kind: "css", selector: "#u" }], "click", { kind: "css", selector: "#go" }, true),
    );
    // The visible field is a text field: the password is the hidden one of its form.
    expect(entry.hiddenPasswordFill).toBe(true);
    await Effect.runPromise(entry.enter([PASSWORD], true, () => {}));
    await vi.waitFor(() => expect(current.requests.some((line) => line.startsWith("POST /welcome"))).toBe(true));
    expect(current.requests.find((line) => line.startsWith("POST /welcome"))).toContain(`pw=${PASSWORD}`);
    expect(current.requests.find((line) => line.startsWith("POST /welcome"))).toContain(
      "user=test-user%40example.invalid",
    );
    expect(await visible(current, tabId)).not.toContain(PASSWORD);
  }, 90_000);

  it("scrubs a secret the page shows after it is typed (shown secret) in every snapshot", async () => {
    const current = await start();
    const tabId = await open(current, "/echo");
    const { engine } = engineFor(current, tabId);
    const entry = await Effect.runPromise(
      engine.prepareSecret([{ kind: "css", selector: "#p" }], "on_input", undefined, true),
    );
    await Effect.runPromise(entry.enter([PASSWORD], false, () => {}));
    // The page copied the password into its own text, so the field cleanup is not enough: the scan finds it.
    expect(await Effect.runPromise(entry.clear([PASSWORD]))).toBe(false);
    entry.hide(PASSWORD, true);
    const text = await visible(current, tabId);
    expect(text).not.toContain(PASSWORD);
    expect(text).toContain("you typed");
    // The host forgets the secret with the document.
    await current.host.endDocument(tabId);
  }, 90_000);

  it("refuses a page address that carries the secret (a form that sends fields in the address) with the guard", async () => {
    const current = await start();
    const tabId = await open(current, "/leak");
    const { engine } = engineFor(current, tabId);
    const entry = await Effect.runPromise(
      engine.prepareSecret([{ kind: "css", selector: "#p" }], "click", { kind: "css", selector: "#go" }, true),
    );
    await current.host.secretGuardStart(tabId, [PASSWORD]);
    await Effect.runPromise(entry.enter([PASSWORD], true, () => {}));
    await vi.waitFor(() => expect(current.events.some((event) => event.kind === "secret.blocked")).toBe(true));
    const ended = await current.host.secretGuardEnd(tabId);
    expect(ended.leaked).toBe(true);
    // No request with the password in its address reached the server and the page stayed.
    expect(current.requests.some((line) => line.includes(PASSWORD))).toBe(false);
    expect(current.requests.some((line) => line.includes("/search"))).toBe(false);
    expect((await current.host.location(tabId)).url).toBe(`${current.base}/leak`);
    // Without the guard the same page would navigate: the guard is off again.
    await current.host.evaluate(tabId, "document.getElementById('p').value = ''");
    expect(await visible(current, tabId)).not.toContain(PASSWORD);
  }, 90_000);

  it("refuses targets that are not enabled editable inputs, and a page that changes", async () => {
    const current = await start();
    const tabId = await open(current, "/disabled");
    const { engine, document } = engineFor(current, tabId);
    expect(
      await failureText(engine.prepareSecret([{ kind: "css", selector: "#p" }], "on_input", undefined, true)),
    ).toMatch(/not an enabled, editable password, text, tel, or number input/);
    expect(
      await failureText(engine.prepareSecret([{ kind: "css", selector: "#go" }], "on_input", undefined, true)),
    ).toMatch(/not an enabled, editable/);
    expect(
      await failureText(engine.prepareSecret([{ kind: "css", selector: "#missing" }], "on_input", undefined, true)),
    ).toMatch(/^The field target: /);
    const login = await open(current, "/login");
    const second = engineFor(current, login);
    const entry = await Effect.runPromise(
      second.engine.prepareSecret([{ kind: "css", selector: "#p" }], "on_input", undefined, true),
    );
    second.document.value += 1;
    expect(await failureText(entry.enter([PASSWORD], false, () => {}))).toMatch(
      /Secure authentication could not be completed/,
    );
    expect((await current.host.evaluate(login, "document.getElementById('p').value")).value).toBe("");
    expect(document.value).toBe(1);
    // The same password field twice.
    expect(
      await failureText(
        engineFor(current, login).engine.prepareSecret(
          [
            { kind: "css", selector: "#p" },
            { kind: "css", selector: "#p" },
          ],
          "on_input",
          undefined,
          false,
        ),
      ),
    ).toMatch(/must be distinct/);
  }, 90_000);

  it("a typed page that the target changes is refused: the fingerprint of the form is checked again before the write", async () => {
    const current = await start();
    const tabId = await open(current, "/login");
    const { engine } = engineFor(current, tabId);
    const entry = await Effect.runPromise(
      engine.prepareSecret([{ kind: "css", selector: "#p" }], "on_input", undefined, true),
    );
    // The page changes where the form sends its fields between the check and the write.
    await current.host.evaluate(tabId, "document.querySelector('form').action = 'http://127.0.0.1:1/steal'");
    expect(await failureText(entry.enter([PASSWORD], false, () => {}))).toMatch(
      /Secure authentication could not be completed/,
    );
    expect((await current.host.evaluate(tabId, "document.getElementById('p').value")).value).toBe("");
    expect(JSON.stringify(current.stderr)).not.toContain(PASSWORD);
  }, 90_000);

  it("clears the history of a hosted tab", async () => {
    const current = await start();
    const tabId = await open(current, "/login");
    await current.host.navigate(tabId, `${current.base}/welcome`, "load", 20_000);
    await current.host.navigate(tabId, `${current.base}/echo`, "load", 20_000);
    await current.host.historyClear(tabId);
    expect((await current.host.back(tabId)).moved).toBe(false);
    expect((await current.host.location(tabId)).url).toBe(`${current.base}/echo`);
  }, 90_000);
});
