import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { BrowserCdpEngine } from "../../backend/browser-cdp";
import {
  cookieBannerRoute,
  hostNavigation,
  modifierMask,
  type RustPageHostPort,
  type RustPageRoute,
  routeEngine,
  rustBrowserPagesEnabled,
} from "../../backend/browser-rust-pages";
import { RustTabSignals, turnRunningChange } from "../../backend/browser-rust-signals";

const OK = { ok: true } as const;

function fakePageHost() {
  const calls: [string, ...unknown[]][] = [];
  const record =
    <A>(name: string, result: A) =>
    (...args: unknown[]) => {
      calls.push([name, ...args]);
      return Promise.resolve(result);
    };
  const host: RustPageHostPort = {
    navigate: record("navigate", { url: "https://a.test/", sameDocument: false, aborted: false, elapsedMs: 1 }),
    reload: record("reload", OK),
    back: record("back", { moved: true }),
    forward: record("forward", { moved: true }),
    location: record("location", { url: "https://a.test/", title: "A" }),
    snapshot: record("snapshot", {
      text: "hello",
      truncated: false,
      elements: [
        {
          ref: "1:main:5",
          role: "button",
          name: "Go",
          description: "",
          tag: "button",
          value: null,
          states: [],
          disabled: false,
          bounds: null,
          frame: null,
        },
      ],
      hasVisualSurface: false,
      hasFrame: false,
      hasRoot: true,
      fallback: false,
    }),
    challenge: record("challenge", {
      detected: null,
      challenge: { vendor: "turnstile", status: "checking" as const, waitedMs: 5, next: "wait" },
    }),
    click: record("click", OK),
    hover: record("hover", OK),
    setChecked: record("setChecked", OK),
    type: record("type", OK),
    press: record("press", OK),
    scroll: record("scroll", OK),
    select: record("select", { selected: ["a"] }),
    drag: record("drag", OK),
    uploadFiles: record("uploadFiles", OK),
    evaluate: record("evaluate", { value: { n: 1 } }),
    screenshot: record("screenshot", { data: Buffer.from("png").toString("base64") }),
    pageContains: record("pageContains", { matched: true }),
    consentStop: record("consentStop", OK),
    paneInput: record("paneInput", OK),
    selectionText: record("selectionText", { text: "selected" }),
    setViewport: record("setViewport", OK),
    nodeCall: record("nodeCall", { value: null }),
    cardFilled: record("cardFilled", OK),
    endDocument: record("endDocument", OK),
    tabsClosedNote: record("tabsClosedNote", { message: null, ownerThreadId: null, ownerAgentId: null }),
  };
  return { host, calls };
}

function setup(hosted: string | null = "h1") {
  const { host, calls } = fakePageHost();
  const state = { document: 3, secret: false, httpSignIn: false };
  let documents = 0;
  const innerCalls: string[] = [];
  const inner = {
    click: () => {
      innerCalls.push("click");
      return Effect.void;
    },
    revealsCardValue: (...values: Array<string | undefined>) => values.includes("4242424242424242"),
    forContents: () => inner,
    label: "inner",
  };
  const route: RustPageRoute = {
    host,
    hostTabId: () => hosted ?? undefined,
    state: () => state,
    documentChanged: () => {
      documents += 1;
    },
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub image, only its bytes are compared.
    createImage: (png) => ({ png }) as never,
  };
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub with only the methods this test reads.
  const engine = routeEngine(inner as unknown as BrowserCdpEngine, route);
  return { engine, calls, innerCalls, state, documents: () => documents };
}

function failureText(result: { _tag: string; failure?: unknown }): string {
  const failure = result.failure;
  if (typeof failure !== "object" || failure === null || !("cause" in failure)) return "";
  return failure.cause instanceof Error ? failure.cause.message : String(failure.cause);
}

const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);

describe("page routing to the Rust browser host", () => {
  it("is off unless CODEBOT_RUST_BROWSER_PAGES is set", () => {
    expect(rustBrowserPagesEnabled({})).toBe(false);
    expect(rustBrowserPagesEnabled({ CODEBOT_RUST_BROWSER_PAGES: "1" })).toBe(true);
  });

  it("leaves a tab without a host tab on the Electron engine", async () => {
    const { engine, calls, innerCalls } = setup(null);
    await run(engine.click({ kind: "ref", ref: "1:main:5", revision: 1 }, {}, undefined, undefined));
    expect(innerCalls).toEqual(["click"]);
    expect(calls).toHaveLength(0);
  });

  it("sends click, hover, type, press, scroll, select, check, drag, upload to the host", async () => {
    const { engine, calls } = setup();
    const ref = { kind: "ref", ref: "1:main:5", revision: 1 } as const;
    let dispatched = 0;
    const mark = () => {
      dispatched += 1;
    };
    await run(engine.click(ref, { button: "right", clickCount: 2, modifiers: ["Shift", "Control"] }, undefined, mark));
    await run(engine.click({ kind: "point", x: 4, y: 5 }, {}, undefined, mark));
    await run(engine.hover(ref, undefined, mark));
    await run(engine.type(ref, "hi", { mode: "replace", submit: true }, undefined, mark));
    await run(engine.type(undefined, "x", {}, undefined, mark));
    await run(engine.press("Enter", undefined, undefined, mark));
    await run(engine.scroll(undefined, 0, 300, undefined, mark));
    await run(engine.selectOption(ref, ["a"], undefined, mark));
    await run(engine.setChecked(ref, true, undefined, mark));
    await run(engine.drag(ref, ref, undefined, mark));
    const assignment = await run(engine.uploadFiles(ref, ["/tmp/a"], () => {}, undefined, mark));
    expect(assignment).toEqual({ inputId: "1:main:5", documentId: "3" });
    expect(dispatched).toBe(11);
    expect(calls.map((call) => call[0])).toEqual([
      "click",
      "click",
      "hover",
      "type",
      "press",
      "type",
      "press",
      "scroll",
      "select",
      "setChecked",
      "drag",
      "uploadFiles",
    ]);
    expect(calls[0]).toEqual(["click", "h1", { ref: "1:main:5", button: "right", clickCount: 2, modifiers: 10 }]);
    expect(calls[1]).toEqual(["click", "h1", { x: 4, y: 5 }]);
    expect(calls[3]).toEqual(["type", "h1", "hi", { ref: "1:main:5", clear: true }]);
    expect(calls[4]).toEqual(["press", "h1", "Enter"]);
    expect(calls[6]).toEqual(["press", "h1", "Enter"]);
    expect(calls[7]).toEqual(["scroll", "h1", { dx: 0, dy: 300 }]);
  });

  it("explains targets the host cannot take", async () => {
    const { engine, calls } = setup();
    const result = await Effect.runPromise(
      Effect.result(engine.click({ kind: "css", selector: "button" }, {}, undefined, undefined)),
    );
    expect(result._tag).toBe("Failure");
    expect(failureText(result)).toContain("accepts only element refs");
    expect(calls).toHaveLength(0);
  });

  it("builds the snapshot from the host and puts the host's challenge text on it", async () => {
    const { engine, calls } = setup();
    const result = await run(
      engine.snapshot({
        tabId: "t",
        revision: 7,
        environment: {
          viewport: { mode: "fill", width: 1, height: 1, deviceScaleFactor: 1, preset: null },
          colorScheme: "system",
          reducedMotion: false,
        },
        diagnostics: [],
        actions: [],
        deadline: Date.now() + 5000,
      }),
    );
    expect(result.challenge).toBeNull();
    expect(result.snapshot).toMatchObject({
      tabId: "t",
      revision: 7,
      title: "A",
      url: "https://a.test/",
      text: "hello",
      challenge: { vendor: "turnstile", status: "checking" },
    });
    expect(result.snapshot.elements[0]?.ref).toBe("1:main:5");
    const challenge = calls.find((call) => call[0] === "challenge");
    expect(challenge?.[2]).toMatchObject({ wait: true, document: 3, secret: false, httpSignIn: false });
  });

  it("evaluates, takes screenshots, waits on text and navigates (document counter moves)", async () => {
    const { engine, calls, documents } = setup();
    expect(await run(engine.evaluate("1", true, 1000, false, 100))).toEqual({ n: 1 });
    expect(await run(engine.screenshot())).toEqual({ png: Buffer.from("png") });
    await run(engine.waitFor({ text: "x", url: "a.test" }, 1000));
    await run(engine.navigate("https://a.test/"));
    expect(documents()).toBe(1);
    expect(calls.map((call) => call[0])).toEqual(["evaluate", "screenshot", "pageContains", "location", "navigate"]);
  });

  it("answers with the host's closed-tab note when a call fails", async () => {
    const { engine, host } = (() => {
      const made = setup();
      return { engine: made.engine, host: made };
    })();
    void host;
    const { host: fake, calls } = fakePageHost();
    fake.click = () => Promise.reject(new Error("unknown tab"));
    fake.tabsClosedNote = (...args) => {
      calls.push(["tabsClosedNote", ...args]);
      return Promise.resolve({ message: "Tab closed: limit.", ownerThreadId: "t", ownerAgentId: null });
    };
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub with only the methods this test reads.
    const closed = routeEngine({ forContents: () => engine } as unknown as BrowserCdpEngine, {
      host: fake,
      hostTabId: () => "h1",
      state: () => ({ document: 0, secret: false, httpSignIn: false }),
      documentChanged: () => {},
      // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub image, only its bytes are compared.
      createImage: (png) => ({ png }) as never,
    });
    const result = await Effect.runPromise(
      Effect.result(closed.click({ kind: "point", x: 1, y: 1 }, {}, undefined, undefined)),
    );
    expect(failureText(result)).toContain("Tab closed: limit.");
    expect(calls).toEqual([["tabsClosedNote", "h1"]]);
  });

  it("maps navigation and modifier masks", async () => {
    const { host, calls } = fakePageHost();
    await hostNavigation(host, "h1", { url: "https://b.test/" }, 5000);
    await hostNavigation(host, "h1", { direction: "back" }, 5000);
    await hostNavigation(host, "h1", { direction: "forward" }, 5000);
    await hostNavigation(host, "h1", { direction: "reload" }, 5000);
    expect(calls.map((call) => call[0])).toEqual(["navigate", "back", "forward", "reload"]);
    expect(modifierMask(["Alt", "Control", "Meta", "Shift"])).toBe(15);
  });
});

describe("cookie banners", () => {
  it("hosted tabs use the host, others keep the Electron script", () => {
    const { host, calls } = fakePageHost();
    const electron: string[] = [];
    const errors: unknown[] = [];
    const run = (action: "refuse" | "stop", hosted: boolean) =>
      cookieBannerRoute(
        action,
        hosted ? { host, hostTabId: "h1" } : undefined,
        () => electron.push(action),
        (e) => errors.push(e),
      );
    run("refuse", false);
    run("stop", false);
    expect(electron).toEqual(["refuse", "stop"]);
    expect(calls).toHaveLength(0);
    run("refuse", true);
    expect(calls).toHaveLength(0);
    run("stop", true);
    expect(calls).toEqual([["consentStop", "h1"]]);
    expect(electron).toHaveLength(2);
  });
});

describe("thread start and stop reach the host at once", () => {
  it("reads the turn events", () => {
    expect(turnRunningChange({ type: "turn-started", threadId: "a" })).toEqual({ threadId: "a", running: true });
    expect(turnRunningChange({ type: "turn-completed", threadId: "a" })).toEqual({ threadId: "a", running: false });
    expect(turnRunningChange({ type: "turn-completed", threadId: "a", continues: true })).toBeNull();
    expect(turnRunningChange({ type: "status" })).toBeNull();
  });

  it("pushes tabsControl once for a start and once for a stop", () => {
    const calls: unknown[][] = [];
    const unused = () => Promise.resolve(OK);
    const signals = new RustTabSignals({
      openTab: () => Promise.resolve({ tabId: "h" }),
      closeTab: unused,
      challengeTakeover: unused,
      tabsHold: unused,
      tabsControl: (...args) => {
        calls.push(args);
        return Promise.resolve(OK);
      },
      tabsTouch: unused,
      tabsFlags: unused,
      tabsMemory: unused,
      tabsRelease: () => Promise.resolve({ slept: [] }),
      tabsShare: unused,
      tabsApplyLimit: () => Promise.resolve({ closed: [] }),
    });
    const running = new Set<string>();
    const turn = (event: { type: string; threadId: string }) => {
      const change = turnRunningChange(event);
      if (!change) return;
      if (change.running) running.add(change.threadId);
      else running.delete(change.threadId);
      signals.control([], running);
    };
    turn({ type: "turn-started", threadId: "a" });
    turn({ type: "turn-started", threadId: "a" });
    turn({ type: "turn-completed", threadId: "a" });
    expect(calls).toEqual([
      [[], ["a"]],
      [[], []],
    ]);
  });

  it("a wait on a hosted page cannot name a filled card value", async () => {
    const { engine, calls } = setup();
    const result = await Effect.runPromise(Effect.result(engine.waitFor({ text: "4242424242424242" }, 1000)));
    expect(result._tag).toBe("Failure");
    expect(failureText(result)).toContain("A wait cannot name a filled card value.");
    expect(calls.some((call) => call[0] === "pageContains")).toBe(false);
  });
});
