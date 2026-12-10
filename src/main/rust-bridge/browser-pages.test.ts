import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isDynamicRecord } from "@codebot/contracts/runtime-values";
import { Effect } from "effect";
import { afterAll, describe, expect, it } from "vitest";
import type { BrowserCdpEngine } from "../../backend/browser-cdp";
import type { BrowserFillFieldsProgress } from "../../backend/browser-fill-fields";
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
import { BROWSER_VALUE_TOO_LARGE } from "../../backend/model-text-limit";

const OK = { ok: true } as const;

const isRecord = isDynamicRecord;

function freshProgress(): BrowserFillFieldsProgress {
  return { confirmed: [], failedIndex: null, uncertainIndex: null, stopped: false };
}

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
    resolveTarget: record("resolveTarget", { backendNodeId: 77, targetId: null, x: 1, y: 2, ref: null }),
    waitFor: record("waitFor", OK),
    evaluate: record("evaluate", { value: { n: 1 } }),
    screenshot: record("screenshot", { data: Buffer.from("png").toString("base64") }),
    pageContains: record("pageContains", { matched: true }),
    consentStop: record("consentStop", OK),
    paneInput: record("paneInput", OK),
    selectionText: record("selectionText", { text: "selected" }),
    setViewport: record("setViewport", OK),
    nodeCall: record("nodeCall", { value: "doc0123" }),
    cardFilled: record("cardFilled", OK),
    endDocument: record("endDocument", OK),
    documentSecret: record("documentSecret", OK),
    automationCall: record("automationCall", { value: false }),
    secretGuardStart: record("secretGuardStart", OK),
    secretGuardEnd: record("secretGuardEnd", { leaked: false }),
    historyClear: record("historyClear", OK),
    httpSignInAnswer: record("httpSignInAnswer", OK),
    signInCookies: record("signInCookies", { set: 1 }),
    cancelDownload: record("cancelDownload", OK),
    handleDialog: record("handleDialog", OK),
    cursorWatch: record("cursorWatch", OK),
    viewportGet: record("viewportGet", { width: null, height: null, scale: null }),
    viewportClear: record("viewportClear", OK),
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
    fillFields: () => {
      innerCalls.push("fillFields");
      return Effect.void;
    },
    revealsCardValue: (...values: Array<string | undefined>) => values.includes("4242424242424242"),
    scrubText: (text: string) => text,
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
  return { engine, calls, innerCalls, state, route, documents: () => documents };
}

function failureText(result: { _tag: string; failure?: unknown }): string {
  const failure = result.failure;
  if (typeof failure !== "object" || failure === null || !("cause" in failure)) return "";
  return failure.cause instanceof Error ? failure.cause.message : String(failure.cause);
}

const uploadDir = mkdtempSync(join(tmpdir(), "cb-pages-upload-"));
const uploadFile = join(uploadDir, "a.txt");
writeFileSync(uploadFile, "fake");
afterAll(() => rmSync(uploadDir, { recursive: true, force: true }));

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
    const assignment = await run(engine.uploadFiles(ref, [uploadFile], () => {}, undefined, mark));
    expect(assignment.inputId).toBe("doc0123:77");
    expect(dispatched).toBe(11);
    expect(calls.map((call) => call[0])).toEqual([
      "click",
      "click",
      "hover",
      "type",
      "type",
      "press",
      "scroll",
      "select",
      "setChecked",
      "drag",
      "resolveTarget",
      "nodeCall",
      "uploadFiles",
    ]);
    expect(calls[0]).toEqual(["click", "h1", { target: ref }, { button: "right", clickCount: 2, modifiers: 10 }]);
    expect(calls[1]).toEqual(["click", "h1", { x: 4, y: 5 }, {}]);
    // The typing options go to the host: no separate Enter press.
    expect(calls[3]).toEqual(["type", "h1", "hi", { target: ref, mode: "replace", submit: true }]);
    expect(calls[4]).toEqual(["type", "h1", "x", { mode: "replace" }]);
    expect(calls[5]).toEqual(["press", "h1", "Enter", undefined, {}]);
    expect(calls[6]).toEqual(["scroll", "h1", { dx: 0, dy: 300 }, {}]);
  });

  it("passes css, role and text targets to the host as they are", async () => {
    const { engine, calls } = setup();
    const css = { kind: "css", selector: "button", nth: 1 } as const;
    const role = { kind: "role", role: "button", name: "Go" } as const;
    const text = { kind: "text", text: "Go", exact: true } as const;
    await run(engine.click(css, {}, undefined, undefined));
    await run(engine.hover(role, undefined, undefined));
    await run(engine.press("Tab", text, undefined, undefined));
    await run(engine.scroll(css, 0, 40, undefined, undefined));
    await run(engine.screenshot(css));
    await run(engine.drag(css, { kind: "point", x: 1, y: 2 }, undefined, undefined));
    expect(calls[0]).toEqual(["click", "h1", { target: css }, {}]);
    expect(calls[1]).toEqual(["hover", "h1", role, {}]);
    expect(calls[2]).toEqual(["press", "h1", "Tab", text, {}]);
    expect(calls[3]).toEqual(["scroll", "h1", { target: css, dx: 0, dy: 40 }, {}]);
    expect(calls[4]).toEqual(["screenshot", "h1", { format: "png", target: css }]);
    expect(calls[5]).toEqual(["drag", "h1", css, { kind: "point", x: 1, y: 2 }, {}]);
  });

  it("gives every host action the time left of its deadline", async () => {
    const { engine, calls } = setup();
    const ref = { kind: "ref", ref: "1:main:5", revision: 1 } as const;
    await run(engine.click(ref, {}, Date.now() + 4000, undefined));
    await run(engine.type(ref, "a", {}, Date.now() + 4000, undefined));
    await run(engine.selectOption(ref, ["a"], Date.now() + 4000, undefined));
    await run(engine.hover(ref, Date.now() + 4000, undefined));
    const limits = calls.map((call) => {
      const options = call.at(-1);
      return isRecord(options) ? options.timeoutMs : undefined;
    });
    expect(limits).toHaveLength(4);
    for (const limit of limits) {
      expect(limit).toBeGreaterThan(0);
      expect(limit).toBeLessThanOrEqual(4000);
    }
  });

  it("fails an action that starts after its deadline with the host's timeout text", async () => {
    const { engine, calls } = setup();
    const result = await Effect.runPromise(
      Effect.result(engine.click({ kind: "ref", ref: "1:main:5", revision: 1 }, {}, Date.now() - 1, undefined)),
    );
    expect(failureText(result)).toBe("Browser wait condition timed out.");
    expect(calls).toHaveLength(0);
  });

  it("lets the host's error text through unchanged", async () => {
    const { host } = fakePageHost();
    host.click = () => Promise.reject(new Error("Stale browser reference. The target changed after the snapshot."));
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub with only the methods this test reads.
    const engine = routeEngine({} as unknown as BrowserCdpEngine, {
      host,
      hostTabId: () => "h1",
      state: () => ({ document: 0, secret: false, httpSignIn: false }),
      documentChanged: () => {},
      // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub image, only its bytes are compared.
      createImage: (png) => ({ png }) as never,
    });
    const result = await Effect.runPromise(
      Effect.result(engine.click({ kind: "ref", ref: "1:main:5", revision: 1 }, {}, undefined, undefined)),
    );
    expect(failureText(result)).toBe("Stale browser reference. The target changed after the snapshot.");
  });

  it("fills form fields through the host with the TS checks and refuses a changed document", async () => {
    const made = setup();
    const fingerprint = JSON.stringify(["[]", ""]);
    const nodeCalls: unknown[][] = [];
    let valueAfter = "";
    // Replace the fake's nodeCall: the state function answers with the fingerprint, then the typed value.
    const route = made.route;
    route.host.nodeCall = (...args) => {
      nodeCalls.push(args);
      const options = args[4];
      if (isRecord(options) && typeof options.insertText === "string") valueAfter = options.insertText;
      return Promise.resolve({ value: args[3] === undefined ? null : JSON.stringify([fingerprint, valueAfter]) });
    };
    const progress = freshProgress();
    await run(made.engine.fillFields(4, [{ ref: "1:main:5", text: "hello" }], Date.now() + 5000, progress, () => {}));
    expect(progress.confirmed).toEqual([0]);
    expect(nodeCalls.some((call) => isRecord(call[4]) && call[4].insertText === "hello")).toBe(true);
    // A document change in the middle stops the fill.
    made.state.document = 3;
    const moving = freshProgress();
    route.host.nodeCall = (...args) => {
      made.state.document += 1;
      return Promise.resolve({ value: JSON.stringify([fingerprint, args.length ? "" : ""]) });
    };
    const result = await Effect.runPromise(
      Effect.result(made.engine.fillFields(4, [{ ref: "1:main:5", text: "x" }], Date.now() + 5000, moving, () => {})),
    );
    expect(result._tag).toBe("Failure");
    expect(moving.confirmed).toEqual([]);
  });

  it("does not take part when the tab is not hosted (fill fields stays on the Electron engine)", async () => {
    const { engine, calls, innerCalls } = setup(null);
    const progress = { confirmed: [], failedIndex: null, uncertainIndex: null, stopped: false };
    await run(engine.fillFields(1, [{ ref: "r", text: "t" }], Date.now() + 1000, progress, () => {}));
    expect(innerCalls).toEqual(["fillFields"]);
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
    // The host gets the options of `BrowserCdpEngine.evaluate` (and the model-facing text for a too large result).
    expect(calls[0]).toEqual([
      "evaluate",
      "h1",
      "1",
      {
        awaitPromise: true,
        timeoutMs: 1000,
        undefinedAsNull: false,
        maxBytes: 100,
        overflowNote: BROWSER_VALUE_TOO_LARGE,
      },
    ]);
    expect(await run(engine.screenshot())).toEqual({ png: Buffer.from("png") });
    await run(
      engine.waitFor({ text: "x", url: "a.test", state: "load", target: { kind: "css", selector: "b" } }, 1000),
    );
    await run(engine.navigate("https://a.test/"));
    expect(documents()).toBe(1);
    expect(calls.map((call) => call[0])).toEqual(["evaluate", "screenshot", "waitFor", "navigate"]);
    expect(calls[2]).toEqual([
      "waitFor",
      "h1",
      { target: { kind: "css", selector: "b" }, text: "x", url: "a.test", state: "load" },
      1000,
    ]);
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
