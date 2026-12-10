// A loopback fake of the central account service (owner QA-E2E-B), scripted from what the TS client sends
// (`src/main/central-auth-manager.ts`). Test values only: no real account, key or service. Every request is recorded
// so a scenario can compare the calls of Electron and of the Tauri shell.
import { createHash } from "node:crypto";
import type { IncomingMessage, ServerResponse } from "node:http";
import { type MockServer, sendJson, startMock } from "./http";

export const ACCOUNT_USER_ID = "e2e-user-1";
export const ACCOUNT_EMAIL = "e2e-user@example.test";
export const ACCOUNT_NAME = "E2E Tester";

export interface AccountCall {
  method: string;
  path: string;
  /** Sorted keys of a JSON body; `null` when the body is empty or not JSON. */
  bodyKeys: string[] | null;
  /** The bearer token matched a session the mock gave out. */
  bearer: "none" | "known" | "unknown";
}

export interface AccountMock extends MockServer {
  calls: AccountCall[];
  /** PKCE checks of the code exchanges: `true` when SHA-256(verifier) matched the challenge. */
  pkce: boolean[];
  /** Sessions still valid (not logged out). */
  liveSessions(): number;
}

interface User {
  id: string;
  email: string;
  name: string | null;
  avatarUrl: string | null;
  analyticsEnabled: boolean | null;
  chatColor?: string | null;
}

interface PendingCode {
  challenge: string;
}

/** The JSON fields the TS client sends to these routes. */
interface RequestBody {
  redirectUri?: unknown;
  codeChallenge?: unknown;
  state?: unknown;
  code?: unknown;
  codeVerifier?: unknown;
  name?: unknown;
  chatColor?: unknown;
}

function parseBody(body: string): { fields: RequestBody; keys: string[] } | null {
  if (!body.trim().startsWith("{")) return null;
  try {
    const fields: RequestBody | null = JSON.parse(body);
    return fields && typeof fields === "object" ? { fields, keys: Object.keys(fields).sort() } : null;
  } catch {
    return null;
  }
}

function text(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

function apiError(response: ServerResponse, status: number, code: string, message: string): void {
  sendJson(response, status, { error: { code, message } });
}

export async function startAccountMock(): Promise<AccountMock> {
  const calls: AccountCall[] = [];
  const pkce: boolean[] = [];
  const sessions = new Set<string>();
  const codes = new Map<string, PendingCode>();
  let counter = 0;
  const user: User = {
    id: ACCOUNT_USER_ID,
    email: ACCOUNT_EMAIL,
    name: ACCOUNT_NAME,
    avatarUrl: null,
    analyticsEnabled: null,
  };
  let origin = "";

  const bearerOf = (request: IncomingMessage): string | null => {
    const header = request.headers.authorization;
    const match = typeof header === "string" ? /^Bearer (.+)$/u.exec(header) : null;
    return match?.[1] ?? null;
  };

  const server = await startMock((request, body, response) => {
    const url = new URL(request.url ?? "/", "http://127.0.0.1");
    const method = request.method ?? "GET";
    const parsed = parseBody(body);
    const fields: RequestBody = parsed?.fields ?? {};
    const token = bearerOf(request);
    calls.push({
      method,
      path: url.pathname,
      bodyKeys: parsed ? parsed.keys : null,
      bearer: token === null ? "none" : sessions.has(token) ? "known" : "unknown",
    });
    const route = `${method} ${url.pathname}`;
    if (route === "GET /health/live") return sendJson(response, 200, { status: "ok" });
    if (route === "POST /v1/auth/oidc/start") {
      const redirectUri = text(fields.redirectUri);
      const challenge = text(fields.codeChallenge);
      const state = text(fields.state);
      if (!redirectUri || !challenge || !state) return apiError(response, 400, "invalid_request", "Missing field.");
      const page = new URL("/authorize", origin);
      page.searchParams.set("redirect_uri", redirectUri);
      page.searchParams.set("state", state);
      page.searchParams.set("challenge", challenge);
      return sendJson(response, 200, { authorizationUrl: page.toString() });
    }
    if (route === "GET /authorize") {
      // The "browser" page: it signs the test user in at once and sends the browser back to the app's loopback.
      const redirectUri = url.searchParams.get("redirect_uri");
      const state = url.searchParams.get("state");
      const challenge = url.searchParams.get("challenge");
      if (!redirectUri || !state || !challenge) return apiError(response, 400, "invalid_request", "Missing field.");
      counter += 1;
      const code = `e2e-code-${counter}`;
      codes.set(code, { challenge });
      const back = new URL(redirectUri);
      back.searchParams.set("code", code);
      back.searchParams.set("state", state);
      response.writeHead(302, { location: back.toString(), "content-length": 0 });
      response.end();
      return;
    }
    if (route === "POST /v1/auth/oidc/exchange") {
      const code = text(fields.code);
      const verifier = text(fields.codeVerifier);
      const pending = code ? codes.get(code) : undefined;
      if (!code || !verifier || !pending) return apiError(response, 400, "invalid_code", "Unknown sign-in code.");
      codes.delete(code);
      const matches = createHash("sha256").update(verifier).digest("base64url") === pending.challenge;
      pkce.push(matches);
      if (!matches) return apiError(response, 400, "invalid_code", "The code verifier does not match.");
      counter += 1;
      const sessionToken = `e2e-session-${counter}`;
      sessions.add(sessionToken);
      return sendJson(response, 200, { sessionToken, user });
    }
    // Everything below needs a session.
    if (token === null || !sessions.has(token)) return apiError(response, 401, "unauthorized", "Sign in first.");
    if (route === "POST /v1/auth/logout") {
      sessions.delete(token);
      response.writeHead(204).end();
      return;
    }
    if (route === "GET /v1/me") return sendJson(response, 200, user);
    if (route === "PATCH /v1/me/profile") {
      const name = fields.name;
      if (name !== null && typeof name !== "string") return apiError(response, 400, "invalid_name", "Invalid name.");
      user.name = name;
      return sendJson(response, 200, user);
    }
    if (route === "PUT /v1/me/chat-color") {
      const color = fields.chatColor;
      if (color !== null && (typeof color !== "string" || !/^#[0-9a-f]{6}$/u.test(color)))
        return apiError(response, 400, "invalid_chat_color", "Invalid color.");
      user.chatColor = color;
      return sendJson(response, 200, user);
    }
    if (route === "GET /v1/mobile-auth/devices" && url.searchParams.get("includeDesktop") === "true") {
      return sendJson(response, 200, {
        sessions: [
          {
            sessionId: "00000000-0000-4000-8000-000000000001",
            name: "E2E Mac",
            kind: "desktop",
            current: true,
            connectedAt: 1_700_000_000_000,
            lastActiveAt: 1_700_000_100_000,
          },
        ],
      });
    }
    return apiError(response, 404, "not_found", `No route ${route} in the e2e account mock.`);
  });
  origin = server.origin;
  return { ...server, calls, pkce, liveSessions: () => sessions.size };
}
