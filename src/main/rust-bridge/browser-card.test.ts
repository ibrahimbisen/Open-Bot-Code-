// Card fill and secure typing routing for hosted pages (fake host). Fake card values only.
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { BrowserCdpEngine } from "../../backend/browser-cdp";
import {
  type CardFillPolicy,
  type RustPageHostPort,
  type RustPageRoute,
  routeEngine,
} from "../../backend/browser-rust-pages";

const CARD = {
  number: "4242 4242 4242 4242",
  securityCode: "123",
  expMonth: 4,
  expYear: 2031,
  nameOnCard: "Test Person",
};

function setup(options: { hosted?: boolean; https?: boolean; page?: () => number } = {}) {
  const calls: Array<{ name: string; selector?: string | undefined; insertText?: string | undefined }> = [];
  const description = (place: string, tag = "input") => ({
    connected: true,
    secure: options.https !== false,
    origin: "https://shop.test",
    tag,
    type: "text",
    multiple: false,
    disabled: false,
    maxLength: -1,
    placeholder: "",
    sendsGet: false,
    network: true,
    place,
  });
  const host = {
    nodeCall: async (
      _tabId: string,
      target: { kind: string; selector?: string },
      fn: string,
      _args: unknown[],
      options: { insertText?: string },
    ) => {
      calls.push({ name: "nodeCall", selector: target.selector, insertText: options.insertText });
      if (fn.includes("place")) return { value: description(`at ${target.selector}`) };
      if (fn.includes("JSON.stringify([this.isConnected") && !fn.includes("expected"))
        return { value: `fp:${target.selector}` };
      if (fn.includes("this.value ?? ''")) return { value: true };
      return { value: null };
    },
    cardFilled: async () => {
      calls.push({ name: "cardFilled" });
      return { ok: true };
    },
    tabsClosedNote: async () => ({ message: null, ownerThreadId: null, ownerAgentId: null }),
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub with only the members this test reads.
  } as unknown as RustPageHostPort;
  const innerCalls: string[] = [];
  const inner = {
    forContents: () => inner,
    rememberCard: () => innerCalls.push("rememberCard"),
    scrubText: (text: string) => text,
    fillCard: () => {
      innerCalls.push("fillCard");
      return Effect.succeed({ filled: [], unconfirmed: [] });
    },
    prepareSecret: () => {
      innerCalls.push("prepareSecret");
      return Effect.succeed({});
    },
  };
  const route: RustPageRoute = {
    host,
    hostTabId: () => (options.hosted === false ? undefined : "h1"),
    state: () => ({ document: options.page?.() ?? 1, secret: false, httpSignIn: false }),
    documentChanged: () => {},
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub with only the members this test reads.
    createImage: (png) => ({ png }) as never,
  };
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub with only the members this test reads.
  const engine = routeEngine(inner as unknown as BrowserCdpEngine, route);
  return { engine, calls, innerCalls };
}

const policy = (log: string[], allow = true): CardFillPolicy => ({
  checkOrigin: (origin) => void log.push(`origin:${origin}`),
  allowFill: () =>
    Effect.sync(() => {
      log.push(`allow:${allow}`);
      return allow;
    }),
  onFill: () => void log.push("onFill"),
});

const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(Effect.result(effect));
const message = (result: { _tag: string; failure?: unknown }) => {
  const failure = result.failure;
  const cause = typeof failure === "object" && failure !== null && "cause" in failure ? failure.cause : failure;
  return cause instanceof Error ? cause.message : String(cause);
};

describe("card fill of a hosted page", () => {
  it("asks the caller before anything is typed and hides the card first", async () => {
    const { engine, calls, innerCalls } = setup();
    const log: string[] = [];
    const refused = await run(
      engine.fillCard({ number: { kind: "css", selector: "#n" } }, CARD, policy(log, false), Date.now() + 5_000),
    );
    expect(refused).toMatchObject({ _tag: "Success", success: { filled: [], unconfirmed: [] } });
    expect(calls.some((call) => call.name === "cardFilled")).toBe(false);
    expect(calls.some((call) => call.insertText !== undefined)).toBe(false);

    log.length = 0;
    const filled = await run(
      engine.fillCard(
        { number: { kind: "css", selector: "#n" }, securityCode: { kind: "css", selector: "#c" } },
        CARD,
        policy(log),
        Date.now() + 5_000,
      ),
    );
    expect(filled).toMatchObject({ _tag: "Success", success: { filled: ["number", "securityCode"] } });
    expect(log).toEqual(["origin:https://shop.test", "origin:https://shop.test", "allow:true", "onFill"]);
    expect(calls.flatMap((call) => (call.insertText === undefined ? [] : [call.insertText]))).toEqual([
      "4242424242424242",
      "123",
    ]);
    // The card was registered as hidden before the first character went in, in the host and in the app's own scrub.
    const hidden = calls.findIndex((call) => call.name === "cardFilled");
    const first = calls.findIndex((call) => call.insertText !== undefined);
    expect(hidden).toBeGreaterThan(-1);
    expect(hidden).toBeLessThan(first);
    expect(innerCalls).toEqual(["rememberCard"]);
  });

  it("refuses a page that is not https, before the caller is asked", async () => {
    const { engine, calls } = setup({ https: false });
    const log: string[] = [];
    const result = await run(
      engine.fillCard({ number: { kind: "css", selector: "#n" } }, CARD, policy(log), Date.now() + 5_000),
    );
    expect(message(result)).toContain("not in an HTTPS page");
    expect(log).toEqual([]);
    expect(calls.some((call) => call.name === "cardFilled")).toBe(false);
  });

  it("stops when the page changes document between the check and the fill", async () => {
    let page = 1;
    const { engine, calls } = setup({ page: () => page });
    const changing: CardFillPolicy = {
      checkOrigin: () => {},
      allowFill: () =>
        Effect.sync(() => {
          page = 2;
          return true;
        }),
      onFill: () => {},
    };
    const result = await run(
      engine.fillCard({ number: { kind: "css", selector: "#n" } }, CARD, changing, Date.now() + 5_000),
    );
    expect(message(result)).toContain("The card page changed");
    expect(calls.some((call) => call.name === "cardFilled")).toBe(false);
  });

  it("does not take a point as a field", async () => {
    const { engine } = setup();
    const result = await run(
      engine.fillCard({ number: { kind: "point", x: 1, y: 2 } }, CARD, policy([]), Date.now() + 5_000),
    );
    expect(message(result)).toContain("requires an element target");
  });

  it("flag off: a tab without a host tab fills and types secrets through the Electron engine", async () => {
    const { engine, calls, innerCalls } = setup({ hosted: false });
    await run(engine.fillCard({ number: { kind: "css", selector: "#n" } }, CARD, policy([]), Date.now() + 5_000));
    await run(engine.prepareSecret([], "enter", undefined, false));
    expect(innerCalls).toEqual(["fillCard", "prepareSecret"]);
    expect(calls).toEqual([]);
  });

  it("secure typing of passwords and codes is refused for a hosted page (takeover instead), with no host call", async () => {
    const { engine, calls, innerCalls } = setup();
    const result = await run(engine.prepareSecret([], "enter", undefined, false));
    expect(message(result)).toContain("secure typing is not available");
    expect(calls).toEqual([]);
    expect(innerCalls).toEqual([]);
  });
});
