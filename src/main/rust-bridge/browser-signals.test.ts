import { describe, expect, it } from "vitest";
import {
  NotifyMap,
  NotifySet,
  type RustTabHostPort,
  RustTabSignals,
  rustTabHeld,
} from "../../backend/browser-rust-signals";
import { rustBrowserLaunchParams, startRustBrowserSignals } from "./browser-signals";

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
    const params = rustBrowserLaunchParams({ profile: "/p", languages: ["de"], systemVersion: "14.1" });
    expect(params).toEqual({ profile: "/p", headless: true, languages: ["de"], systemVersion: "14.1" });
    expect("idleCloseMs" in params || "sleep" in params).toBe(false);
  });
});
