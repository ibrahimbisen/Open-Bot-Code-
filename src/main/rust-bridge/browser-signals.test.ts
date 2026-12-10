import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import {
  NotifyMap,
  NotifySet,
  type RustTabHostPort,
  RustTabSignals,
  rustTabHeld,
} from "../../backend/browser-rust-signals";
import { RustBrowserHost } from "./browser";
import {
  browserDownloadOffer,
  browserIdleCloseMs,
  DEFAULT_BROWSER_ORDER,
  rustBrowserLaunchParams,
  startRustBrowserSignals,
  stopRustBrowserSignals,
  systemBrowsersAllowed,
} from "./browser-signals";

const OK = { ok: true } as const;

function fakeHost() {
  const calls: [string, ...unknown[]][] = [];
  const host: RustTabHostPort = {
    openTab: (url, options) => {
      calls.push(["openTab", url, options]);
      return Promise.resolve({ tabId: "h1" });
    },
    closeTab: (tabId) => {
      calls.push(["closeTab", tabId]);
      return Promise.resolve(OK);
    },
    challengeTakeover: (tabId) => {
      calls.push(["challengeTakeover", tabId]);
      return Promise.resolve(OK);
    },
    tabsHold: (tabId, held) => {
      calls.push(["tabsHold", tabId, held]);
      return Promise.resolve(OK);
    },
    tabsControl: (sessions, running) => {
      calls.push(["tabsControl", sessions, running]);
      return Promise.resolve(OK);
    },
    tabsTouch: (tabId) => {
      calls.push(["tabsTouch", tabId]);
      return Promise.resolve(OK);
    },
    tabsFlags: (tabId, flags) => {
      calls.push(["tabsFlags", tabId, flags]);
      return Promise.resolve(OK);
    },
    tabsMemory: (low) => {
      calls.push(["tabsMemory", low]);
      return Promise.resolve(OK);
    },
    tabsRelease: (running) => {
      calls.push(["tabsRelease", running]);
      return Promise.resolve({ slept: [] });
    },
    tabsShare: (tabId, threadId) => {
      calls.push(["tabsShare", tabId, threadId]);
      return Promise.resolve(OK);
    },
    tabsApplyLimit: (limit) => {
      calls.push(["tabsApplyLimit", limit]);
      return Promise.resolve({ closed: ["h1"] });
    },
  };
  return { host, calls };
}

const idle = { viewShown: false, busy: false, httpSignIn: false, takeoverSignIn: false, teachRecording: false };

describe("in-use tab signal", () => {
  it("is held for every in-use cause and released when it ends", () => {
    const { host, calls } = fakeHost();
    const signals = new RustTabSignals(host);
    signals.attach("t", "h1");
    const state = { ...idle };
    const push = () => signals.hold("t", rustTabHeld(state));
    push();
    for (const cause of ["viewShown", "busy", "httpSignIn", "takeoverSignIn", "teachRecording"] as const) {
      state[cause] = true;
      push();
      expect(signals.lastHeld("t")).toBe(true);
      state[cause] = false;
      push();
      expect(signals.lastHeld("t")).toBe(false);
    }
    const holds = calls.filter((call) => call[0] === "tabsHold").map((call) => call[2]);
    expect(holds).toEqual([false, true, false, true, false, true, false, true, false, true, false]);
  });

  it("pushes once per change, not repeatedly", () => {
    const { host, calls } = fakeHost();
    const signals = new RustTabSignals(host);
    signals.attach("t", "h1");
    for (let i = 0; i < 5; i += 1) signals.hold("t", true);
    for (let i = 0; i < 5; i += 1) signals.hold("t", false);
    expect(calls.filter((call) => call[0] === "tabsHold")).toHaveLength(2);
    const flags = { sharedContext: false, uploads: false, secret: false, takeover: false, userControl: false };
    signals.flags("t", flags);
    signals.flags("t", { ...flags });
    signals.flags("t", { ...flags, takeover: true });
    expect(calls.filter((call) => call[0] === "tabsFlags")).toHaveLength(2);
    signals.memory(true);
    signals.memory(true);
    signals.memory(false);
    expect(calls.filter((call) => call[0] === "tabsMemory")).toHaveLength(2);
    const sessions = [{ tabId: "t", threadId: "th" }];
    signals.control(sessions, new Set(["th"]));
    signals.control(sessions, ["th"]);
    expect(calls.filter((call) => call[0] === "tabsControl")).toEqual([
      ["tabsControl", [{ tabId: "h1", threadId: "th" }], ["th"]],
    ]);
  });

  it("sends a hold again after a failed push and ignores tabs the host does not know", async () => {
    const { host, calls } = fakeHost();
    const errors: string[] = [];
    let fail = true;
    host.tabsHold = (...args) => {
      calls.push(["tabsHold", ...args]);
      return fail ? Promise.reject(new Error("x")) : Promise.resolve({ ok: true });
    };
    const signals = new RustTabSignals(host, (what) => errors.push(what));
    signals.hold("unknown", true);
    signals.touch("unknown");
    expect(calls).toHaveLength(0);
    signals.attach("t", "h1");
    signals.hold("t", true);
    await Promise.resolve();
    await Promise.resolve();
    fail = false;
    signals.hold("t", true);
    expect(errors).toEqual(["tabsHold"]);
    expect(calls.filter((call) => call[0] === "tabsHold")).toHaveLength(2);
  });

  it("maps ids, shares, touches, closes and stops after the host closed a tab for the limit", async () => {
    const { host, calls } = fakeHost();
    const signals = new RustTabSignals(host);
    expect(await signals.open({ ownerThreadId: "th", agentTabLimit: 3 })).toBe("h1");
    signals.attach("t", "h1");
    signals.touch("t");
    signals.share("t", "th2");
    signals.release(new Set(["b", "a"]));
    expect(calls.map((call) => call.slice(0, 3))).toEqual([
      ["openTab", "about:blank", { ownerThreadId: "th", agentTabLimit: 3 }],
      ["tabsTouch", "h1"],
      ["tabsShare", "h1", "th2"],
      ["tabsRelease", ["a", "b"]],
    ]);
    signals.applyLimit(1);
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(signals.attached("t")).toBe(false);
  });

  it("after the host's browser ended: no push to its old tabs, and control and memory are sent again", () => {
    const { host, calls } = fakeHost();
    const signals = new RustTabSignals(host);
    signals.attach("t", "h1");
    const sessions = [{ tabId: "t", threadId: "th" }];
    signals.control(sessions, ["th"]);
    signals.memory(true);
    signals.detachAll();
    expect(signals.attached("t")).toBe(false);
    signals.hold("t", true);
    signals.touch("t");
    signals.control([], ["th"]);
    signals.control([], ["th"]);
    signals.memory(true);
    expect(calls.map((call) => call[0])).toEqual(["tabsControl", "tabsMemory", "tabsControl", "tabsMemory"]);
  });

  it("notifies when the shared tab state sets change", () => {
    let changes = 0;
    const set = new NotifySet<string>(() => (changes += 1));
    set.add("a");
    set.add("a");
    set.delete("b");
    set.delete("a");
    const map = new NotifyMap<string, number>(() => (changes += 1));
    map.set("a", 1);
    map.delete("a");
    map.clear();
    expect(changes).toBe(4);
  });
});

describe("flag off", () => {
  it("makes no host and no call", async () => {
    expect(await startRustBrowserSignals({ env: {}, profile: "/x" })).toBeNull();
    const { host, calls } = fakeHost();
    expect(await startRustBrowserSignals({ env: {}, profile: "/x", host })).toBeNull();
    expect(calls).toHaveLength(0);
  });

  it("with the flag on and a host: signals; launch turns idle close and sleep off", async () => {
    const { host } = fakeHost();
    expect(await startRustBrowserSignals({ env: { CODEBOT_RUST_BROWSER: "1" }, profile: "/x", host })).toBeInstanceOf(
      RustTabSignals,
    );
    const params = rustBrowserLaunchParams({ env: {}, profile: "/p", languages: ["de"], systemVersion: "14.1" });
    expect(params).toEqual({
      profile: "/p",
      headless: true,
      lazy: true,
      chromeRoot: join("/", "chrome-for-testing"),
      systemChrome: true,
      browserOrder: DEFAULT_BROWSER_ORDER,
      download: false,
      browserIdleCloseMs: 5 * 60_000,
      importElectronCookies: "/",
      languages: ["de"],
      systemVersion: "14.1",
    });
    expect("idleCloseMs" in params || "sleep" in params).toBe(false);
  });
});

describe("which browser the host starts", () => {
  const profile = join("/data", "CodeBot", "codebot-rust-browser");

  it("uses an installed browser (Brave first), then the downloaded one next to the profile, and never downloads", () => {
    const params = rustBrowserLaunchParams({ env: {}, profile });
    expect(params.chromeRoot).toBe(join("/data", "CodeBot", "chrome-for-testing"));
    expect(params.systemChrome).toBe(true);
    expect(params.browserOrder).toBe("brave,chrome,edge,chromium");
    expect(params.download).toBe(false);
    expect(params.lazy).toBe(true);
    expect(params.chromePath).toBeUndefined();
    expect(rustBrowserLaunchParams({ env: { CODEBOT_BROWSER_ORDER: " chrome,edge " }, profile }).browserOrder).toBe(
      "chrome,edge",
    );
  });

  it("closes the browser after CODEBOT_BROWSER_IDLE_MINUTES without tabs (default 5, 0 = never)", () => {
    expect(browserIdleCloseMs({})).toBe(300_000);
    expect(browserIdleCloseMs({ CODEBOT_BROWSER_IDLE_MINUTES: "2" })).toBe(120_000);
    expect(browserIdleCloseMs({ CODEBOT_BROWSER_IDLE_MINUTES: "0.5" })).toBe(30_000);
    expect(browserIdleCloseMs({ CODEBOT_BROWSER_IDLE_MINUTES: "0" })).toBeUndefined();
    for (const bad of ["-1", "soon", "Infinity"])
      expect(browserIdleCloseMs({ CODEBOT_BROWSER_IDLE_MINUTES: bad })).toBe(300_000);
    expect(
      "browserIdleCloseMs" in rustBrowserLaunchParams({ env: { CODEBOT_BROWSER_IDLE_MINUTES: "0" }, profile }),
    ).toBe(false);
  });

  it("never uses an installed browser in tests and e2e (a browser folder or the switch is set)", () => {
    expect(systemBrowsersAllowed({})).toBe(true);
    expect(systemBrowsersAllowed({ CODEBOT_CHROME_ROOT: "/test/chrome" })).toBe(false);
    expect(systemBrowsersAllowed({ CODEBOT_BROWSER_SYSTEM: "0" })).toBe(false);
    expect(systemBrowsersAllowed({ CODEBOT_BROWSER_SYSTEM: " off " })).toBe(false);
    expect(systemBrowsersAllowed({ CODEBOT_CHROME_ROOT: "/test/chrome", CODEBOT_BROWSER_SYSTEM: "1" })).toBe(true);
    expect(rustBrowserLaunchParams({ env: { CODEBOT_CHROME_ROOT: "/test/chrome" }, profile }).systemChrome).toBe(false);
    expect(rustBrowserLaunchParams({ env: { CODEBOT_BROWSER_SYSTEM: "false" }, profile }).systemChrome).toBe(false);
  });

  it("gives the browser the in-app browser's cookies once (data folder of the profile), unless switched off", () => {
    expect(rustBrowserLaunchParams({ env: {}, profile }).importElectronCookies).toBe(join("/data", "CodeBot"));
    for (const off of ["0", "false", " OFF "])
      expect(
        "importElectronCookies" in rustBrowserLaunchParams({ env: { CODEBOT_BROWSER_COOKIE_IMPORT: off }, profile }),
      ).toBe(false);
  });

  it("takes the folder from the option, and the environment wins over both", () => {
    expect(rustBrowserLaunchParams({ env: {}, profile, chromeRoot: "/opt/chrome" }).chromeRoot).toBe("/opt/chrome");
    expect(
      rustBrowserLaunchParams({ env: { CODEBOT_CHROME_ROOT: " /env/chrome " }, profile, chromeRoot: "/opt/chrome" })
        .chromeRoot,
    ).toBe("/env/chrome");
  });

  it("answers the HTTP sign-in of sites only where this browser shows the pages", () => {
    expect(rustBrowserLaunchParams({ env: {}, profile }).siteSignIn).toBeUndefined();
    expect(rustBrowserLaunchParams({ env: { CODEBOT_RUST_BROWSER: "1" }, profile }).siteSignIn).toBeUndefined();
    expect(
      rustBrowserLaunchParams({ env: { CODEBOT_RUST_BROWSER: "1", CODEBOT_RUST_BROWSER_PAGES: "1" }, profile })
        .siteSignIn,
    ).toBe(true);
  });

  it("CODEBOT_CHROME_PATH names the program", () => {
    expect(rustBrowserLaunchParams({ env: { CODEBOT_CHROME_PATH: "/usr/bin/chromium" }, profile }).chromePath).toBe(
      "/usr/bin/chromium",
    );
    expect(rustBrowserLaunchParams({ env: { CODEBOT_CHROME_PATH: "  " }, profile }).chromePath).toBeUndefined();
  });

  it("the host gets these parameters when it is started, and the flag off starts nothing", async () => {
    const launched: unknown[] = [];
    const real = RustBrowserHost.prototype.launch;
    RustBrowserHost.prototype.launch = (params) => {
      launched.push(params);
      return Promise.reject(new Error("stop here"));
    };
    try {
      const errors: string[] = [];
      expect(
        await startRustBrowserSignals({
          env: { CODEBOT_RUST_BROWSER: "1", CODEBOT_CHROME_DOWNLOAD: "0" },
          profile,
          onError: (what) => errors.push(what),
        }),
      ).toBeNull();
      expect(errors).toEqual(["launch"]);
      expect(launched).toEqual([
        {
          profile,
          headless: true,
          lazy: true,
          chromeRoot: join("/data", "CodeBot", "chrome-for-testing"),
          systemChrome: true,
          browserOrder: DEFAULT_BROWSER_ORDER,
          download: false,
          browserIdleCloseMs: 300_000,
          importElectronCookies: join("/data", "CodeBot"),
        },
      ]);
      await startRustBrowserSignals({ env: {}, profile });
      expect(launched).toHaveLength(1);
    } finally {
      RustBrowserHost.prototype.launch = real;
    }
  });
});

describe("the download of Chrome Headless Shell", () => {
  function setup(answers: boolean[], env: NodeJS.ProcessEnv = {}) {
    const dir = mkdtempSync(join(tmpdir(), "obc-offer-"));
    const file = join(dir, "sub", "browser-download-offer.json");
    const downloads: string[] = [];
    const errors: string[] = [];
    let asked = 0;
    let now = 1_000_000;
    const offer = browserDownloadOffer({
      host: {
        downloadBrowser: (root) => {
          downloads.push(root ?? "");
          return Promise.resolve({ program: "/x" });
        },
      },
      chromeRoot: "/root",
      file,
      env,
      ask: () => {
        asked += 1;
        return Promise.resolve(answers.shift() ?? false);
      },
      onError: (what) => errors.push(what),
      now: () => now,
    });
    return {
      offer,
      file,
      downloads,
      errors,
      asked: () => asked,
      later: (ms: number) => {
        now += ms;
      },
      done: () => rmSync(dir, { recursive: true, force: true }),
    };
  }

  it("downloads only after a yes, asking once for callers at the same time", async () => {
    const t = setup([true]);
    try {
      expect(await Promise.all([t.offer(), t.offer()])).toEqual([true, true]);
      expect(t.asked()).toBe(1);
      expect(t.downloads).toEqual(["/root"]);
    } finally {
      t.done();
    }
  });

  it("remembers a no for 30 days, then asks again", async () => {
    const t = setup([false, true]);
    try {
      expect(await t.offer()).toBe(false);
      expect(JSON.parse(readFileSync(t.file, "utf8"))).toEqual({ declinedAt: 1_000_000 });
      t.later(29 * 24 * 3_600_000);
      expect(await t.offer()).toBe(false);
      expect(t.asked()).toBe(1);
      t.later(2 * 24 * 3_600_000);
      expect(await t.offer()).toBe(true);
      expect(t.asked()).toBe(2);
      expect(t.downloads).toHaveLength(1);
    } finally {
      t.done();
    }
  });

  it("never asks with CODEBOT_CHROME_DOWNLOAD=0, and a failed download is reported, not thrown", async () => {
    for (const off of ["0", "false", "OFF", " off "]) {
      const t = setup([true], { CODEBOT_CHROME_DOWNLOAD: off });
      try {
        expect(await t.offer()).toBe(false);
        expect(t.asked()).toBe(0);
      } finally {
        t.done();
      }
    }
    const dir = mkdtempSync(join(tmpdir(), "obc-offer-"));
    const errors: string[] = [];
    try {
      const offer = browserDownloadOffer({
        host: { downloadBrowser: () => Promise.reject(new Error("network")) },
        chromeRoot: "/root",
        file: join(dir, "offer.json"),
        env: {},
        ask: () => Promise.resolve(true),
        onError: (what) => errors.push(what),
      });
      expect(await offer()).toBe(false);
      expect(errors).toEqual(["downloadBrowser"]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("ends the host process after the start-up check: nothing of the agents' browser runs until it is used", async () => {
    const real = { launch: RustBrowserHost.prototype.launch, park: RustBrowserHost.prototype.park };
    let parked = 0;
    RustBrowserHost.prototype.launch = () =>
      Promise.resolve({ product: null, protocolVersion: null, lazy: true, browser: { program: "/x", kind: "brave" } });
    RustBrowserHost.prototype.park = () => {
      parked += 1;
      return true;
    };
    try {
      const signals = await startRustBrowserSignals({
        env: { CODEBOT_RUST_BROWSER: "1" },
        profile: join(tmpdir(), "obc-park", "codebot-rust-browser"),
      });
      expect(signals).toBeInstanceOf(RustTabSignals);
      expect(parked).toBe(1);
    } finally {
      Object.assign(RustBrowserHost.prototype, real);
      stopRustBrowserSignals();
    }
  });

  it("without a browser the app keeps its own browser and asks in the background", async () => {
    const real = RustBrowserHost.prototype.launch;
    RustBrowserHost.prototype.launch = () =>
      Promise.resolve({ product: null, protocolVersion: null, lazy: true, browser: null });
    const dir = mkdtempSync(join(tmpdir(), "obc-offer-"));
    try {
      let asked = 0;
      const signals = await startRustBrowserSignals({
        env: { CODEBOT_RUST_BROWSER: "1" },
        profile: join(dir, "codebot-rust-browser"),
        askBrowserDownload: () => {
          asked += 1;
          return Promise.resolve(false);
        },
      });
      expect(signals).toBeNull();
      expect(asked).toBe(1);
      // The "Not now" is written after the answer.
      await vi.waitFor(() => expect(existsSync(join(dir, "browser-download-offer.json"))).toBe(true));
    } finally {
      RustBrowserHost.prototype.launch = real;
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
