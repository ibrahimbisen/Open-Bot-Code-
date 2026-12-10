import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { RustBrowserHost, resolveBrowserHostBinary, rustBrowserEnabled } from "./browser";

const target = process.env.CARGO_TARGET_DIR ?? "";
const binary = resolveBrowserHostBinary({ CARGO_TARGET_DIR: target });
const chromeRoot = join(
  process.env.CB_BROWSER_ROOT ??
    join(process.env.HOME ?? process.env.USERPROFILE ?? "", "Developer", "browser-test-root"),
  "chrome",
);
const built = target !== "" && existsSync(join(target, "debug", "codebot-browser-host"));
const hasChrome = existsSync(join(chromeRoot, "158.0.8127.107"));

describe("rust browser host adapter", () => {
  it("is off unless the flag is set", () => {
    expect(rustBrowserEnabled({})).toBe(false);
    expect(rustBrowserEnabled({ CODEBOT_RUST_BROWSER: "1" })).toBe(true);
  });

  // A stand-in host (POSIX: a Node script) that answers BUSY to the first two tries of every call, then ok.
  it.skipIf(process.platform === "win32")(
    "sends a call again when the host answered BUSY (it was not run)",
    async () => {
      const dir = mkdtempSync(join(tmpdir(), "obc-busy-"));
      const script = join(dir, "busy-host.js");
      writeFileSync(
        script,
        `#!${process.execPath}
const { createInterface } = require("node:readline");
const tries = new Map();
createInterface({ input: process.stdin }).on("line", (line) => {
  const { id, method } = JSON.parse(line);
  const seen = (tries.get(method) ?? 0) + 1;
  tries.set(method, seen);
  const reply = seen <= 2
    ? { id, ok: false, error: { code: "BUSY", message: "too many running requests" } }
    : { id, ok: true, result: { method, tries: seen, title: "a\\u2028b\\u2029c" } };
  process.stdout.write(JSON.stringify(reply) + "\\n");
});
`,
      );
      chmodSync(script, 0o755);
      const host = new RustBrowserHost(script);
      try {
        // The title holds U+2028 and U+2029 written raw (as serde_json does): still one reply line.
        expect(await host.call("tabs")).toEqual({ method: "tabs", tries: 3, title: "a\u2028b\u2029c" });
      } finally {
        host.close();
        rmSync(dir, { recursive: true, force: true });
      }
    },
  );

  // A stand-in host (POSIX: a Node script) that writes "<pid> <method> <params>" for every request.
  it.skipIf(process.platform === "win32")(
    "parks the host process until a call needs it, then starts it again with the last launch and settings",
    async () => {
      const dir = mkdtempSync(join(tmpdir(), "obc-park-"));
      const script = join(dir, "park-host.js");
      const log = join(dir, "calls.log");
      writeFileSync(
        script,
        `#!${process.execPath}
const { appendFileSync } = require("node:fs");
let pending = "";
process.stdin.on("data", (chunk) => {
  pending += chunk;
  let at;
  while ((at = pending.indexOf("\\n")) !== -1) {
    const { id, method, params } = JSON.parse(pending.slice(0, at));
    pending = pending.slice(at + 1);
    appendFileSync(${JSON.stringify(log)}, process.pid + " " + method + " " + JSON.stringify(params) + "\\n");
    const result = method === "launch" ? { lazy: true, product: null, protocolVersion: null, browser: { program: "/x", kind: "chrome" } }
      : method === "openTab" ? { tabId: "T1" } : { ok: true };
    process.stdout.write(JSON.stringify({ id, ok: true, result }) + "\\n");
  }
});
process.stdin.on("end", () => process.exit(0));
`,
      );
      chmodSync(script, 0o755);
      const calls = () =>
        existsSync(log)
          ? readFileSync(log, "utf8")
              .trim()
              .split("\n")
              .map((line) => line.split(" ", 2))
          : [];
      const host = new RustBrowserHost(script);
      try {
        await host.launch({ profile: "/p", headless: true });
        expect(host.park()).toBe(false);
        await host.launch({ profile: "/p", lazy: true });
        await host.tabsControl([], ["thread-1"]);
        expect(host.park()).toBe(true);
        expect(host.parked).toBe(true);
        const first = calls();
        expect(first.map(([, method]) => method)).toEqual(["launch", "launch", "tabsControl"]);
        // Answered here, no host process: nothing runs in it yet.
        expect(await host.tabs()).toEqual([]);
        expect(await host.downloads()).toEqual([]);
        expect(await host.tabsMemory(true)).toEqual({ ok: true });
        expect(await host.tabsApplyLimit(3)).toEqual({ closed: [] });
        expect(calls()).toHaveLength(first.length);
        // A tab needs the host: a new process gets the last launch, then the remembered settings, then the call.
        expect(await host.openTab("about:blank")).toEqual({ tabId: "T1" });
        expect(host.parked).toBe(false);
        const again = calls().slice(first.length);
        expect(again.map(([, method]) => method)).toEqual(["launch", "tabsControl", "tabsMemory", "openTab"]);
        expect(again[0]?.[0]).not.toBe(first[0]?.[0]);
        expect(readFileSync(log, "utf8")).toContain('launch {"profile":"/p","lazy":true}');
      } finally {
        host.close();
        rmSync(dir, { recursive: true, force: true });
      }
    },
  );

  it.skipIf(!built)("reports unknown methods and a missing browser", async () => {
    const host = new RustBrowserHost(binary);
    try {
      await expect(host.call("nope")).rejects.toMatchObject({ code: "UNKNOWN_METHOD" });
      await expect(host.snapshot("x")).rejects.toMatchObject({ code: "BROWSER" });
    } finally {
      host.close();
    }
  });

  it.skipIf(!built || !hasChrome)("drives a page and returns the snapshot JSON shape", async () => {
    const dir = mkdtempSync(join(tmpdir(), "cb-browser-ts-"));
    const host = new RustBrowserHost(binary);
    try {
      await host.launch({ profile: join(dir, "profile"), chromeRoot });
      const { tabId } = await host.openTab("data:text/html,<button>Hi</button><p>hello</p>");
      const snapshot = await host.snapshot(tabId);
      expect(snapshot.elements.map((element) => element.name)).toEqual(["Hi"]);
      expect(snapshot.elements[0]?.ref).toMatch(/^\d+:main:\d+$/);
      expect(snapshot.text).toContain("hello");
      await host.cardFilled(tabId, "4242424242424242", "737");
      expect((await host.scrubText(tabId, "pay 4242 4242 4242 4242 cvc 737")).text).toBe("pay •••• 4242 cvc •••");
      expect(await host.describeTargets(tabId, [snapshot.elements[0]?.ref ?? ""])).toEqual([
        { tag: "button", text: "Hi", item: "Hi hello" },
      ]);
      await host.closeBrowser();
    } finally {
      host.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it.skipIf(!built || !hasChrome)("hovers and sets checkboxes through the host", async () => {
    const dir = mkdtempSync(join(tmpdir(), "cb-browser-ts-"));
    const host = new RustBrowserHost(binary);
    try {
      await host.launch({ profile: join(dir, "profile"), chromeRoot });
      const page =
        "data:text/html,<input type=checkbox id=c aria-label=Agree><button id=b onmouseover=\"document.title='over'\">Menu</button><input id=t aria-label=Name>";
      const { tabId } = await host.openTab(page);
      const snapshot = await host.snapshot(tabId);
      const ref = (name: string) => snapshot.elements.find((element) => element.name === name)?.ref ?? "";
      await host.hover(tabId, ref("Menu"));
      expect((await host.location(tabId)).title).toBe("over");
      await host.setChecked(tabId, ref("Agree"), true);
      expect(await host.call("eval", { tabId, expression: "document.getElementById('c').checked" })).toEqual({
        value: true,
      });
      await expect(host.setChecked(tabId, ref("Name"), true)).rejects.toMatchObject({
        message: expect.stringContaining("Target is not checkable."),
      });
      await host.closeBrowser();
    } finally {
      host.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it.skipIf(!built || !hasChrome)("acts on css, role and text targets with the TS error texts", async () => {
    const dir = mkdtempSync(join(tmpdir(), "cb-browser-ts-"));
    const host = new RustBrowserHost(binary);
    try {
      await host.launch({ profile: join(dir, "profile"), chromeRoot });
      const page =
        "data:text/html,<title>t</title><button class=b onclick=\"document.title='one'\">One</button><button class=b onclick=\"document.title='two'\">Two</button><input aria-label=Email><p>Plain words</p>";
      const { tabId } = await host.openTab(page);
      await expect(host.click(tabId, { target: { kind: "css", selector: ".b" } })).rejects.toMatchObject({
        message: expect.stringContaining(
          "CSS selector is ambiguous (at least 2 matches): .b. No input was sent. Candidates:",
        ),
      });
      await expect(host.click(tabId, { target: { kind: "css", selector: ".b", nth: 4 } })).rejects.toMatchObject({
        message: "css .b nth=4 has no match at that index: it matches 2 elements, and nth counts from 0.",
      });
      await expect(
        host.click(tabId, { target: { kind: "role", role: "button", name: "Missing" } }),
      ).rejects.toMatchObject({
        message: "No element matches role button \u201cMissing\u201d.",
      });
      await host.click(tabId, { target: { kind: "role", role: "button", name: "Two" } });
      expect((await host.location(tabId)).title).toBe("two");
      await host.click(tabId, { target: { kind: "text", text: "One" } });
      expect((await host.location(tabId)).title).toBe("one");
      await host.type(tabId, "a@b.c", { target: { kind: "role", role: "textbox", name: "Email" } });
      expect(await host.evaluate(tabId, "document.querySelector('input').value")).toEqual({ value: "a@b.c" });
      const found = await host.resolveTarget(tabId, { kind: "css", selector: ".b", nth: 1 });
      expect(found.backendNodeId).toBeGreaterThan(0);
      await host.waitFor(tabId, { text: "Plain words", target: { kind: "css", selector: "input" } }, 3_000);
      await expect(host.waitFor(tabId, { text: "not on the page" }, 400)).rejects.toMatchObject({
        message: "Browser wait condition timed out.",
      });
      expect((await host.findText(tabId, "Two"))[0]).toMatchObject({ role: "button", targetId: null });
      expect((await host.snapshot(tabId)).title).toBe("one");
      await host.closeBrowser();
    } finally {
      host.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it.skipIf(!built || !hasChrome)("re-checks refs against the deadline and guards the typing focus", async () => {
    const dir = mkdtempSync(join(tmpdir(), "cb-browser-ts-"));
    const host = new RustBrowserHost(binary);
    try {
      await host.launch({ profile: join(dir, "profile"), chromeRoot });
      const page =
        "data:text/html,<button id=b>Go</button><button id=r>Name</button><input id=a aria-label=A><input id=o aria-label=Other><input id=s aria-label=Steal onfocus=\"document.getElementById('o').focus()\">";
      const { tabId } = await host.openTab(page);
      const snapshot = await host.snapshot(tabId);
      const ref = (name: string) => snapshot.elements.find((element) => element.name === name)?.ref ?? "";
      await host.evaluate(tabId, "document.getElementById('b').hidden = true");
      await expect(host.click(tabId, { ref: ref("Go") })).rejects.toMatchObject({
        message: "Element reference is no longer visible.",
      });
      await host.evaluate(tabId, "document.getElementById('r').textContent = 'Other name'");
      await expect(host.click(tabId, { ref: ref("Name") })).rejects.toMatchObject({
        message: "Stale browser reference. The target changed after the snapshot.",
      });
      await expect(host.click(tabId, { ref: ref("Name") }, { timeoutMs: 0 })).rejects.toMatchObject({
        message: "Browser wait condition timed out.",
      });
      await expect(host.type(tabId, "x", { ref: ref("Steal") })).rejects.toMatchObject({
        message: "The page moved focus away from the target before typing. Nothing was typed. Take a fresh snapshot.",
      });
      await host.type(tabId, "abc", { ref: ref("A"), mode: "replace", submit: true });
      expect(await host.evaluate(tabId, "document.getElementById('a').value")).toEqual({ value: "abc" });
      await host.closeBrowser();
    } finally {
      host.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it.skipIf(!built || !hasChrome)("limits agent tabs, closes the least used and explains why", async () => {
    const dir = mkdtempSync(join(tmpdir(), "cb-browser-ts-"));
    const host = new RustBrowserHost(binary);
    try {
      await host.launch({ profile: join(dir, "profile"), chromeRoot });
      const owner = { ownerThreadId: "t1", ownerAgentId: "a1", agentTabLimit: 2 };
      const first = await host.openTab("about:blank", owner);
      const second = await host.openTab("about:blank", owner);
      await host.openTab("about:blank", owner);
      const ids = (await host.tabs()).map((tab) => tab.tabId);
      expect(ids).not.toContain(first.tabId);
      expect(ids).toContain(second.tabId);
      const note = await host.tabsClosedNote(first.tabId);
      expect(note.message).toContain(
        `Browser tab ${first.tabId} is closed: the browser tab limit for agents was reached`,
      );
      await expect(host.openTab("about:blank", { ...owner, agentTabLimit: 9, tabLimit: 2 })).rejects.toThrow(
        "The browser can have up to 2 open tabs.",
      );
      const none = await host.challenge(second.tabId);
      expect(none.challenge).toBeNull();
      await host.closeBrowser();
    } finally {
      host.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it.skipIf(!built || !hasChrome)(
    "sleeps and wakes a tab, applies the identity, answers a location question",
    async () => {
      const dir = mkdtempSync(join(tmpdir(), "cb-browser-ts-"));
      const host = new RustBrowserHost(binary);
      try {
        await host.launch({ profile: join(dir, "profile"), chromeRoot, languages: ["de-DE"], systemVersion: "15.2.1" });
        const identity = await host.identity();
        expect(identity?.userAgent).toMatch(/ Chrome\/\d+\.0\.0\.0 Safari\/537\.36$/u);
        expect(identity?.userAgent).not.toContain("Headless");
        expect(identity?.acceptLanguage).toBe("de-DE,de");
        const { tabId } = await host.openTab("data:text/html,<title>Sleeper</title><p>hello</p>", {
          ownerThreadId: "t1",
        });
        await host.tabsFlags(tabId, { held: true });
        expect((await host.tabsSleepSweep()).slept).toEqual([]);
        await host.tabsFlags(tabId, { held: false });
        expect(await host.tabSleep(tabId)).toEqual({ slept: true });
        expect(await host.tabSleepState(tabId)).toMatchObject({ sleeping: true, title: "Sleeper" });
        expect((await host.tabPreview(tabId)).format).toBe("jpeg");
        expect(await host.tabWake(tabId)).toEqual({ woke: true });
        expect((await host.snapshot(tabId)).text).toContain("hello");
        expect(await host.locationRequest(tabId)).toEqual({ request: null });
        await host.tabsMemory(true);
        await host.closeBrowser();
      } finally {
        host.close();
        rmSync(dir, { recursive: true, force: true });
      }
    },
  );
});
