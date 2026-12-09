import { isMobileConnectDevelopmentHost } from "@codebot/contracts/mobile-connect";

export function buildContentSecurityPolicy(
  packaged: boolean,
  developmentSignalUrl?: string,
  selfHostedSignalOrigin?: string | null,
): string {
  const selfHostedSignalSource = selfHostedSignalOrigin ? ` ${selfHostedSignalOrigin}` : "";
  const developmentSources = packaged
    ? ""
    : ` http://localhost:* ws://localhost:*${developmentSignalSource(developmentSignalUrl)}`;
  const developmentImageSources = packaged ? "" : " http://127.0.0.1:* http://localhost:*";

  return [
    "default-src 'self'",
    "script-src 'self'",
    "style-src 'self' 'unsafe-inline'",
    `img-src 'self' data: codebot-attachment: codebot-remote-attachment: codebot-avatar: codebot-remote-avatar: codebot-server-logo: codebot-remote-server-logo: https:${developmentImageSources}`,
    "font-src 'self' data:",
    "media-src 'self' blob: codebot-attachment: codebot-remote-attachment:",
    `connect-src 'self' codebot-attachment: codebot-remote-attachment: ws://127.0.0.1:*${selfHostedSignalSource}${developmentSources}`,
    "object-src 'none'",
    "frame-src 'self' codebot-attachment: codebot-remote-attachment: codebot-visual: codebot-remote-visual: http://127.0.0.1:* http://localhost:*",
    "base-uri 'none'",
  ].join("; ");
}

/** Where the app serves the Velm web bundle on its own origin (`scripts/stage-velm-web.ts`, flag CODEBOT_VELM). */
export const VELM_PAGE_PREFIX = "/velm/";

/**
 * The policy of the Velm pages (the Velm iframe in the main window, `/velm/*.html`). Only these pages may reach
 * velmd's API on this computer (`http://127.0.0.1:<port>`): the app's own policy keeps plain HTTP to this computer
 * closed. It is the Velm pages' own policy (their meta tag) with the network narrowed to this computer, plus
 * `frame-ancestors`, which a meta tag cannot give: only the app's own pages may frame them.
 */
export function buildVelmContentSecurityPolicy(): string {
  return [
    "default-src 'self'",
    "script-src 'self' 'wasm-unsafe-eval'",
    "style-src 'self' 'unsafe-inline'",
    "img-src 'self' data: blob: https:",
    "font-src 'self'",
    "connect-src 'self' blob: data: http://127.0.0.1:* http://localhost:*",
    "frame-src 'self'",
    "frame-ancestors 'self'",
    "object-src 'none'",
    "base-uri 'none'",
    "form-action 'none'",
  ].join("; ");
}

/** True for a document of the Velm bundle: a path under `/velm/` of a trusted app URL (the caller checks trust). */
export function isVelmPageUrl(url: string | null | undefined): boolean {
  if (!url) return false;
  try {
    return new URL(url).pathname.startsWith(VELM_PAGE_PREFIX);
  } catch {
    return false;
  }
}

export interface PolicyTarget {
  readonly url: string;
  /** Electron's `resourceType` of the response (`mainFrame`, `subFrame`, `script`, ...). */
  readonly resourceType: string;
}

/**
 * The policy a response of the app's own origin gets: the app's policy for the window itself, the Velm policy for a
 * Velm page in a frame, and none for anything else (scripts, styles and other files have no policy of their own). A
 * Velm page that some navigation put in a window itself gets the app's policy, which keeps loopback HTTP closed.
 */
export function policyFor(target: PolicyTarget, appPolicy: string, isTrusted: (url: string) => boolean): string | null {
  if (!isTrusted(target.url)) return null;
  if (target.resourceType === "mainFrame") return appPolicy;
  if (target.resourceType === "subFrame" && isVelmPageUrl(target.url)) return buildVelmContentSecurityPolicy();
  return null;
}

export function readSelfHostedSignalOrigin(
  authApiUrl: string | undefined,
  signalUrl: string | undefined,
): string | null {
  if (!signalUrl) return null;
  if (!authApiUrl) throw new Error("CODEBOT_REMOTE_SIGNAL_URL needs CODEBOT_AUTH_API_URL.");
  const url = new URL(signalUrl);
  if (url.protocol !== "wss:" || url.username !== "" || url.password !== "") {
    throw new Error("CODEBOT_REMOTE_SIGNAL_URL must be a wss: URL without credentials.");
  }
  return url.origin;
}

function developmentSignalSource(value: string | undefined): string {
  if (!value) return "";
  try {
    const url = new URL(value);
    if (
      url.protocol !== "ws:" ||
      !isMobileConnectDevelopmentHost(url.hostname) ||
      url.username !== "" ||
      url.password !== ""
    ) {
      return "";
    }
    return ` ${url.origin}`;
  } catch {
    return "";
  }
}
