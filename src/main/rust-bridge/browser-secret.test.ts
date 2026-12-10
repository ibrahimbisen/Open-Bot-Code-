// Secure typing and remote viewer extras of hosted pages with a FAKE host (no browser): which host calls are made, in which
// order, and that the typed secret (a fake password) only travels where the page needs it.
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { BrowserCdpEngine } from "../../backend/browser-cdp";
import {
  electronCursorType,
  type HostedViewerState,
  type RustPageHostPort,
  type RustPageRoute,
  routeEngine,
  ViewerViewports,
} from "../../backend/browser-rust-pages";
import {
  SECRET_BUTTON_READY_FUNCTION,
  SECRET_ENTER_VALID_FUNCTION,
  SECRET_FINGERPRINT_FUNCTION,
  SECRET_KIND_FUNCTION,
  SECRET_SCAN_FUNCTION,
  SECRET_SELECT_FUNCTION,
  SECRET_TARGET_FUNCTION,
} from "../../backend/browser-secret-fields";

const PASSWORD = "test-password-123";
const OK = { ok: true } as const;

type Call = [string, ...unknown[]];

function fakeHost(overrides: { target?: unknown; scan?: boolean; fingerprints?: string[] } = {}) {
  const calls: Call[] = [];
  const order: string[] = [];
  const prints = [...(overrides.fingerprints ?? [])];
  const nodeCall: RustPageHostPort["nodeCall"] = (_tab, target, declaration, args = [], options = {}) => {
    calls.push(["nodeCall", target, declaration.slice(0, 40), args, options]);
    if (declaration === SECRET_TARGET_FUNCTION) return Promise.resolve({ value: overrides.target ?? "https://a.test" });
    if (declaration.includes("DOCUMENT") || declaration.includes("documentNode"))
      return Promise.resolve({ value: "doc-1" });
    if (declaration === SECRET_FINGERPRINT_FUNCTION)
      return Promise.resolve({ value: prints.shift() ?? '["input","password"]' });
    if (declaration === SECRET_KIND_FUNCTION)
      return Promise.resolve({ value: { password: true, oneTimeCode: false, hiddenPassword: false, network: true } });
    if (declaration === SECRET_ENTER_VALID_FUNCTION) return Promise.resolve({ value: true });
    if (declaration === SECRET_SELECT_FUNCTION || declaration === SECRET_BUTTON_READY_FUNCTION)
      return Promise.resolve({ value: null });
    if (declaration === SECRET_SCAN_FUNCTION) return Promise.resolve({ value: overrides.scan ?? false });
    return Promise.resolve({ value: true });
  };
  const host: RustPageHostPort = {
    navigate: () => Promise.reject(new Error("unused")),
    reload: () => Promise.reject(new Error("unused")),
    back: () => Promise.reject(new Error("unused")),
    forward: () => Promise.reject(new Error("unused")),
    location: () => Promise.resolve({ url: "https://a.test/", title: "A" }),
    snapshot: () => Promise.reject(new Error("unused")),
    challenge: () => Promise.reject(new Error("unused")),
    click: (...args: unknown[]) => {
      calls.push(["click", ...args]);
      order.push("click");
      return Promise.resolve(OK);
    },
    hover: () => Promise.reject(new Error("unused")),
    setChecked: () => Promise.reject(new Error("unused")),
    type: () => Promise.reject(new Error("unused")),
    press: (...args: unknown[]) => {
      calls.push(["press", ...args]);
      order.push("press");
      return Promise.resolve(OK);
    },
    scroll: () => Promise.reject(new Error("unused")),
    select: () => Promise.reject(new Error("unused")),
    drag: () => Promise.reject(new Error("unused")),
    uploadFiles: () => Promise.reject(new Error("unused")),
    resolveTarget: (...args: unknown[]) => {
      calls.push(["resolveTarget", ...args]);
      return Promise.resolve({ backendNodeId: 7 + calls.length, targetId: null, x: 1, y: 2, ref: null });
    },
    waitFor: () => Promise.reject(new Error("unused")),
    evaluate: () => Promise.resolve({ value: null }),
    screenshot: () => Promise.reject(new Error("unused")),
    pageContains: () => Promise.reject(new Error("unused")),
    tabsClosedNote: () => Promise.resolve({ message: null, ownerThreadId: null, ownerAgentId: null }),
    consentStop: () => Promise.resolve(OK),
    paneInput: () => Promise.resolve(OK),
    selectionText: () => Promise.resolve({ text: null }),
    setViewport: (...args: unknown[]) => {
      calls.push(["setViewport", ...args]);
      return Promise.resolve(OK);
    },
    nodeCall,
    cardFilled: () => Promise.resolve(OK),
    endDocument: () => Promise.resolve(OK),
    documentSecret: async (...args: unknown[]) => {
      order.push("documentSecret:start");
      await new Promise((resolve) => setTimeout(resolve, 20));
      order.push("documentSecret:done");
      calls.push(["documentSecret", ...args]);
      return OK;
    },
    automationCall: (...args: unknown[]) => {
      calls.push(["automationCall", ...args]);
      return Promise.resolve({ value: overrides.scan ?? false });
    },
    secretGuardStart: () => Promise.resolve(OK),
    secretGuardEnd: () => Promise.resolve({ leaked: false }),
    historyClear: () => Promise.resolve(OK),
    httpSignInAnswer: () => Promise.resolve(OK),
    signInCookies: () => Promise.resolve({ set: 0 }),
    cancelDownload: () => Promise.resolve(OK),
    handleDialog: (...args: unknown[]) => {
      calls.push(["handleDialog", ...args]);
      return Promise.resolve(OK);
    },
    cursorWatch: () => Promise.resolve(OK),
    viewportGet: () => Promise.resolve({ width: 800, height: 600, scale: 2 }),
    viewportClear: () => {
      calls.push(["viewportClear"]);
      return Promise.resolve(OK);
    },
  };
  return { host, calls, order };
}

function engineWith(host: RustPageHostPort, extra: Partial<RustPageRoute> = {}, document = { value: 1 }) {
  const remembered: string[] = [];
  const stub = {
    forContents: () => stub,
    scrubText: (text: string) => text,
    rememberDocumentSecret: (secret: string, shown: boolean) => remembered.push(`${shown}:${secret.length}`),
    dialog: { id: "electron", type: "alert", message: "from electron", agent: false },
  };
  const route: RustPageRoute = {
    host,
    hostTabId: () => "h1",
    state: () => ({ document: document.value, secret: false, httpSignIn: false }),
    documentChanged: () => {},
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub image, never read.
    createImage: (png) => ({ png }) as never,
    ...extra,
  };
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub with the few engine members these tests read.
  return { engine: routeEngine(stub as unknown as BrowserCdpEngine, route), remembered, document };
}

const FIELD = { kind: "css", selector: "#p" } as const;

describe("secure typing of a hosted page with a fake host", () => {
  it("types the secret only through nodeCall of the field, then submits with Enter", async () => {
    const { host, calls } = fakeHost();
    const { engine } = engineWith(host);
    const entry = await Effect.runPromise(engine.prepareSecret([FIELD], "enter", undefined, true));
    expect(entry.origin).toBe("https://a.test");
    expect(entry.kinds).toEqual([{ password: true, oneTimeCode: false }]);
    let sent = 0;
    await Effect.runPromise(entry.enter([PASSWORD], false, () => (sent += 1)));
    expect(sent).toBe(1);
    const withSecret = calls.filter((call) => JSON.stringify(call).includes(PASSWORD));
    expect(withSecret).toHaveLength(1);
    expect(withSecret[0]?.[0]).toBe("nodeCall");
    expect(withSecret[0]?.[4]).toMatchObject({ focus: true, insertText: PASSWORD, frameWorld: true });
    expect(calls.at(-1)).toEqual(["press", "h1", "Enter"]);
  });

  it("refuses a target that is not an editable input of the page, with the TS text", async () => {
    const { host } = fakeHost({ target: false });
    const { engine } = engineWith(host);
    const result = await Effect.runPromise(Effect.result(engine.prepareSecret([FIELD], "on_input", undefined, true)));
    expect(result._tag).toBe("Failure");
    const text =
      result._tag === "Failure" ? (result.failure.cause instanceof Error ? result.failure.cause.message : "") : "";
    expect(text).toBe(
      "The field target is not an enabled, editable password, text, tel, or number input of this page. Target the input itself, not its label or container.",
    );
  });

  it("stops before typing when the page changed after the check, or a fingerprint differs", async () => {
    const changed = fakeHost();
    const doc = { value: 1 };
    const first = engineWith(changed.host, {}, doc);
    const entry = await Effect.runPromise(first.engine.prepareSecret([FIELD], "on_input", undefined, true));
    doc.value = 2;
    const result = await Effect.runPromise(Effect.result(entry.enter([PASSWORD], false, () => {})));
    expect(result._tag).toBe("Failure");
    expect(JSON.stringify(changed.calls)).not.toContain(PASSWORD);

    const different = fakeHost({ fingerprints: ["a", "b"] });
    const second = engineWith(different.host);
    const other = await Effect.runPromise(second.engine.prepareSecret([FIELD], "on_input", undefined, true));
    const refused = await Effect.runPromise(Effect.result(other.enter([PASSWORD], false, () => {})));
    expect(refused._tag).toBe("Failure");
    expect(JSON.stringify(different.calls)).not.toContain(PASSWORD);
  });

  it("scans the page and the field's document for the secret and registers it with the host before the next host call", async () => {
    const { host, calls, order } = fakeHost();
    const { engine, remembered } = engineWith(host);
    const entry = await Effect.runPromise(engine.prepareSecret([FIELD], "on_input", undefined, true));
    expect(await Effect.runPromise(entry.clear([PASSWORD]))).toBe(true);
    expect(calls.some((call) => call[0] === "automationCall" && call[2] === SECRET_SCAN_FUNCTION)).toBe(true);
    entry.hide(PASSWORD, true);
    expect(remembered).toEqual([`true:${PASSWORD.length}`]);
    // The next call through the route waits for the host to know the secret.
    await Effect.runPromise(engine.pageStatus());
    expect(order.slice(-2)).toEqual(["documentSecret:start", "documentSecret:done"]);
  });

  it("cleanup reports false when the page still holds the secret", async () => {
    const { host } = fakeHost({ scan: true });
    const { engine } = engineWith(host);
    const entry = await Effect.runPromise(engine.prepareSecret([FIELD], "on_input", undefined, true));
    expect(await Effect.runPromise(entry.clear([PASSWORD]))).toBe(false);
  });

  it("flag off: a tab that is not hosted keeps the Electron engine (no host call)", async () => {
    const { host, calls } = fakeHost();
    const { engine } = engineWith(host, { hostTabId: () => undefined });
    expect(engine.dialog).toMatchObject({ id: "electron" });
    expect(calls).toEqual([]);
  });
});

describe("remote viewer extras of a hosted page with a fake host", () => {
  function viewerState() {
    let open: { id: string; type: "alert" | "confirm"; message: string } | undefined;
    const listeners = new Set<() => void>();
    const cursors = new Set<(css: string) => void>();
    const viewer: HostedViewerState = {
      dialog: () => open,
      onDialogChange: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      onCursor: (listener) => {
        cursors.add(listener);
        return () => cursors.delete(listener);
      },
    };
    return {
      viewer,
      show: (dialog: typeof open) => {
        open = dialog;
        for (const listener of listeners) listener();
      },
      cursor: (css: string) => {
        for (const listener of cursors) listener(css);
      },
      listeners,
      cursors,
    };
  }

  it("shows the page's dialog to viewers (never agent-owned) and answers it through the host", async () => {
    const { host, calls } = fakeHost();
    const state = viewerState();
    const { engine } = engineWith(host, { viewer: state.viewer });
    expect(engine.dialog).toBeUndefined();
    let changes = 0;
    const stop = engine.onDialogChange(() => (changes += 1));
    state.show({ id: "d1", type: "confirm", message: "Sure?" });
    expect(changes).toBe(1);
    expect(engine.dialog).toEqual({ id: "d1", type: "confirm", message: "Sure?", agent: false });
    await Effect.runPromise(engine.answerPersonDialog("d1", true));
    expect(calls).toContainEqual(["handleDialog", "h1", true]);
    const stale = await Effect.runPromise(Effect.result(engine.answerPersonDialog("old", true)));
    expect(stale._tag).toBe("Failure");
    stop();
    expect(state.listeners.size).toBe(0);
  });

  it("maps the page's CSS cursor to the Electron names the viewers know", () => {
    expect(electronCursorType("pointer")).toBe("hand");
    expect(electronCursorType("default")).toBe("pointer");
    expect(electronCursorType("auto")).toBe("pointer");
    expect(electronCursorType("text")).toBe("text");
    expect(electronCursorType("grab")).toBe("grab");
  });

  it("flag off: without viewer state the Electron engine's dialog and cursor stay in charge", () => {
    const { host } = fakeHost();
    const { engine } = engineWith(host);
    expect(engine.dialog).toMatchObject({ id: "electron" });
    expect(engine.onCursorChange).toBeUndefined();
  });

  it("gives the page its size back after the last viewer leaves, newest viewer first while others stay", async () => {
    const { host, calls } = fakeHost();
    const viewports = new ViewerViewports(host);
    const a = { width: 400, height: 300 };
    const b = { width: 200, height: 100 };
    await viewports.push("t", a);
    await viewports.push("t", b);
    await viewports.release("t", b);
    await viewports.release("t", a);
    await viewports.release("t", a);
    expect(calls.filter((call) => call[0] === "setViewport").map((call) => call.slice(2))).toEqual([
      [400, 300, 1],
      [200, 100, 1],
      [400, 300, 1],
      [800, 600, 2],
    ]);
  });
});
