// Sign-in of hosted tabs with a FAKE host (no browser): when the person is asked for an HTTP sign-in, and what the import of a
// sign-in window sets in a hosted tab. The real host and Chrome are in browser-signin-chrome.test.ts.
import type { BrowserSignInStorage } from "@codebot/contracts/team-protocol/browser-sign-in-storage-v1";
import type { BrowserSignInCookie } from "@codebot/contracts/team-protocol/browser-sign-in-v1";
import { describe, expect, it } from "vitest";
import {
  type HostedSignInChallenge,
  hostedSignInPrompt,
  importHostedSignIn,
  type RustSignInHostPort,
  signInStorageScript,
} from "../../backend/browser-rust-signin";

const challenge = (overrides: Partial<HostedSignInChallenge> = {}): HostedSignInChallenge => ({
  url: "https://a.test/private",
  origin: "https://a.test",
  scheme: "basic",
  realm: "vault",
  refused: false,
  ...overrides,
});

describe("who is asked for an HTTP sign-in", () => {
  it("asks for Basic and Digest on https, with the origin and realm the host reported", () => {
    expect(hostedSignInPrompt(challenge(), false)).toEqual({
      origin: "https://a.test",
      realm: "vault",
      refused: false,
    });
    expect(hostedSignInPrompt(challenge({ scheme: "Digest", refused: true }), false)).toEqual({
      origin: "https://a.test",
      realm: "vault",
      refused: true,
    });
  });

  it("does not ask on a plain connection, for other schemes, or while a typed secret is on the page", () => {
    expect(
      hostedSignInPrompt(challenge({ url: "http://a.test/private", origin: "http://a.test" }), false),
    ).toBeUndefined();
    for (const scheme of ["negotiate", "ntlm", "bearer"])
      expect(hostedSignInPrompt(challenge({ scheme }), false)).toBeUndefined();
    expect(hostedSignInPrompt(challenge(), true)).toBeUndefined();
    expect(hostedSignInPrompt(challenge({ url: "not an address" }), false)).toBeUndefined();
  });
});

const cookie = (domain: string, name = "sid"): BrowserSignInCookie => ({
  name,
  value: "v",
  domain,
  path: "/",
  secure: true,
  httpOnly: true,
  sameSite: "lax",
  expirationDate: null,
});

function fakeHost(result: { set?: number; stored?: unknown; fail?: "cookies" | "storage" } = {}) {
  const calls: [string, ...unknown[]][] = [];
  const host: Pick<RustSignInHostPort, "signInCookies" | "evaluate"> = {
    signInCookies: (tabId, cookies) => {
      calls.push(["signInCookies", tabId, cookies.map((entry) => entry.domain)]);
      return result.fail === "cookies"
        ? Promise.reject(new Error("host gone"))
        : Promise.resolve({ set: result.set ?? 0 });
    },
    evaluate: (tabId, expression, options) => {
      calls.push(["evaluate", tabId, expression, options]);
      return result.fail === "storage"
        ? Promise.reject(new Error("host gone"))
        : Promise.resolve({ value: result.stored });
    },
  };
  return { host, calls };
}

describe("import of a sign-in window into a hosted tab", () => {
  const storage: BrowserSignInStorage = { origin: "https://app.a.test", entries: [{ name: "token", value: "t\"1'" }] };

  it("sets only the cookies that fit the page's host and counts what the browser took", async () => {
    const { host, calls } = fakeHost({ set: 2, stored: 1 });
    const page = new URL("https://app.a.test/home");
    const counts = await importHostedSignIn(
      host,
      "h1",
      page,
      [cookie(".a.test"), cookie("app.a.test", "b"), cookie("other.test", "c"), cookie("evil-a.test", "d")],
      storage,
      5_000,
    );
    expect(counts).toEqual({ cookies: 2, storage: 1 });
    expect(calls[0]).toEqual(["signInCookies", "h1", [".a.test", "app.a.test"]]);
    expect(calls[1]).toEqual(["evaluate", "h1", signInStorageScript(storage), { timeoutMs: 5_000 }]);
  });

  it("writes storage only for the page's own origin and only when there are entries", async () => {
    const { host, calls } = fakeHost({ stored: 3 });
    const page = new URL("https://app.a.test/home");
    expect(
      await importHostedSignIn(host, "h1", page, [], { origin: "https://other.a.test", entries: storage.entries }, 1),
    ).toEqual({
      cookies: 0,
      storage: 0,
    });
    expect(await importHostedSignIn(host, "h1", page, [], { origin: page.origin, entries: [] }, 1)).toEqual({
      cookies: 0,
      storage: 0,
    });
    expect(await importHostedSignIn(host, "h1", page, [cookie("other.test")], null, 1)).toEqual({
      cookies: 0,
      storage: 0,
    });
    expect(calls).toEqual([]);
  });

  it("counts a failing host or an answer that is not a number as nothing set", async () => {
    const page = new URL("https://app.a.test/");
    const broken = fakeHost({ fail: "cookies", stored: 1 });
    expect(await importHostedSignIn(broken.host, "h1", page, [cookie(".a.test")], storage, 1)).toEqual({
      cookies: 0,
      storage: 1,
    });
    const noStorage = fakeHost({ set: 1, fail: "storage" });
    expect(await importHostedSignIn(noStorage.host, "h1", page, [cookie(".a.test")], storage, 1)).toEqual({
      cookies: 1,
      storage: 0,
    });
    const odd = fakeHost({ stored: "yes" });
    expect(await importHostedSignIn(odd.host, "h1", page, [], storage, 1)).toEqual({ cookies: 0, storage: 0 });
  });

  it("the storage script is the one the Electron tab runs: origin check, setItem per entry, count", () => {
    const script = signInStorageScript(storage);
    expect(script).toContain("if (location.origin !== origin) return 0;");
    expect(script).toContain("localStorage.setItem(name, value)");
    expect(script.endsWith(`(${JSON.stringify(storage.origin)}, ${JSON.stringify([["token", "t\"1'"]])})`)).toBe(true);
  });
});
