import { describe, expect, it } from "vitest";
import {
  buildContentSecurityPolicy,
  buildVelmContentSecurityPolicy,
  isVelmPageUrl,
  policyFor,
  readSelfHostedSignalOrigin,
} from "./content-security-policy";

describe("buildContentSecurityPolicy", () => {
  it("allows no analytics endpoint in a packaged app", () => {
    const connect = buildContentSecurityPolicy(true)
      .split("; ")
      .find((directive) => directive.startsWith("connect-src "));

    expect(connect).toBe("connect-src 'self' codebot-attachment: codebot-remote-attachment: ws://127.0.0.1:*");
    expect(connect).not.toContain("analytics");
    expect(connect).not.toContain("localhost");
  });

  it.each([true, false])("allows no https: source in connect-src when packaged=%s", (packaged) => {
    const connect = buildContentSecurityPolicy(
      packaged,
      "ws://192.168.1.143:3101/v1/signal",
      "wss://signal.example.com",
    )
      .split("; ")
      .find((directive) => directive.startsWith("connect-src "));

    expect(connect).not.toContain("https:");
    expect(connect).not.toContain("analytics");
  });

  it.each([true, false])("allows loopback viewer frames when packaged=%s", (packaged) => {
    const directives = buildContentSecurityPolicy(packaged).split("; ");
    expect(directives.find((directive) => directive.startsWith("frame-src "))).toBe(
      "frame-src 'self' codebot-attachment: codebot-remote-attachment: codebot-visual: codebot-remote-visual: http://127.0.0.1:* http://localhost:*",
    );
    expect(directives.find((directive) => directive.startsWith("script-src "))).toBe("script-src 'self'");
  });

  it("lets the renderer play an attachment recording, but only from the attachment schemes", () => {
    const policy = buildContentSecurityPolicy(true);

    expect(policy).toContain("media-src 'self' blob: codebot-attachment: codebot-remote-attachment:");
    expect(policy).not.toContain("media-src 'self' blob: codebot-attachment: codebot-remote-attachment: https:");
  });

  it("keeps local development sources", () => {
    const policy = buildContentSecurityPolicy(false, "ws://192.168.1.143:3101/v1/signal");

    expect(policy).toContain("http://localhost:*");
    expect(policy).toContain("ws://localhost:*");
    expect(policy).toContain("ws://192.168.1.143:3101");
  });

  it("does not add public or production Signal origins through the development option", () => {
    expect(buildContentSecurityPolicy(false, "ws://signal.example.com/v1/signal")).not.toContain(
      "ws://signal.example.com",
    );
    expect(buildContentSecurityPolicy(true, "ws://192.168.1.143:3101/v1/signal")).not.toContain(
      "ws://192.168.1.143:3101",
    );
  });

  it("adds only the origin of a self-hosted Signal to connect-src", () => {
    const origin = readSelfHostedSignalOrigin("https://api.example.com", "wss://signal.example.com:8443/v1/signal");
    const connect = buildContentSecurityPolicy(true, undefined, origin)
      .split("; ")
      .find((directive) => directive.startsWith("connect-src "));

    expect(origin).toBe("wss://signal.example.com:8443");
    expect(connect).toContain(" wss://signal.example.com:8443");
    expect(readSelfHostedSignalOrigin(undefined, undefined)).toBeNull();
  });

  it.each([
    [undefined, "wss://signal.example.com/v1/signal", "CODEBOT_REMOTE_SIGNAL_URL needs CODEBOT_AUTH_API_URL."],
    ["https://api.example.com", "ws://signal.example.com/v1/signal", "must be a wss: URL"],
    ["https://api.example.com", "https://signal.example.com/v1/signal", "must be a wss: URL"],
    ["https://api.example.com", "wss://user:pass@signal.example.com/v1/signal", "must be a wss: URL"],
  ])("refuses a self-hosted Signal URL with auth API %s and Signal %s", (authApiUrl, signalUrl, message) => {
    expect(() => readSelfHostedSignalOrigin(authApiUrl, signalUrl)).toThrow(message);
  });
});

describe("the Velm page policy", () => {
  const directive = (policy: string, name: string) => policy.split("; ").find((entry) => entry.startsWith(`${name} `));
  const trusted = (url: string) => url.startsWith("codebot-app://app/");

  it.each([true, false])("keeps plain HTTP to this computer closed in the app itself when packaged=%s", (packaged) => {
    const connect = directive(buildContentSecurityPolicy(packaged), "connect-src") ?? "";
    expect(connect).not.toContain("http://127.0.0.1");
    expect(directive(buildContentSecurityPolicy(packaged), "frame-src")).toContain("'self'");
  });

  it("lets only the Velm pages reach velmd on this computer, with WebAssembly and nothing remote", () => {
    const policy = buildVelmContentSecurityPolicy();
    expect(directive(policy, "connect-src")).toBe(
      "connect-src 'self' blob: data: http://127.0.0.1:* http://localhost:*",
    );
    expect(directive(policy, "script-src")).toBe("script-src 'self' 'wasm-unsafe-eval'");
    expect(directive(policy, "frame-ancestors")).toBe("frame-ancestors 'self'");
    expect(directive(policy, "object-src")).toBe("object-src 'none'");
    expect(directive(policy, "form-action")).toBe("form-action 'none'");
    expect(policy).not.toContain("'unsafe-eval'");
    expect(policy).not.toMatch(/connect-src[^;]*https?:(?!\/\/(127\.0\.0\.1|localhost):)/u);
  });

  it("chooses the policy by frame and path", () => {
    const app = buildContentSecurityPolicy(true);
    const velm = buildVelmContentSecurityPolicy();
    const page = "codebot-app://app/velm/boards.html?board=plan&embed=1";
    expect(policyFor({ url: "codebot-app://app/index.html", resourceType: "mainFrame" }, app, trusted)).toBe(app);
    expect(policyFor({ url: page, resourceType: "subFrame" }, app, trusted)).toBe(velm);
    // A Velm page as the window itself gets the app's policy (loopback HTTP stays closed).
    expect(policyFor({ url: page, resourceType: "mainFrame" }, app, trusted)).toBe(app);
    expect(policyFor({ url: "codebot-app://app/velm/embed.js", resourceType: "script" }, app, trusted)).toBeNull();
    expect(policyFor({ url: "codebot-app://app/other/x.html", resourceType: "subFrame" }, app, trusted)).toBeNull();
    expect(policyFor({ url: "https://example.com/velm/x.html", resourceType: "subFrame" }, app, trusted)).toBeNull();
    expect(isVelmPageUrl("http://localhost:5173/velm/index.html")).toBe(true);
    expect(isVelmPageUrl("codebot-app://app/velmish/index.html")).toBe(false);
    expect(isVelmPageUrl("not a url")).toBe(false);
    expect(isVelmPageUrl(undefined)).toBe(false);
  });
});
