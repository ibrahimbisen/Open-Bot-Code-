// Records `isAuthenticationError` of the TS ACP client for failure texts into tests/fixtures/acp-auth.cases.json
// (the function is private there: its three lines are repeated here on top of the real `classifyUserError`).
// Run: bun crates/providers/tests/ts/record-acp-auth.ts
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { classifyUserError } from "../../../../packages/user-errors/src/index";

const texts = [
  "", "RequestError: Authentication required", "RequestError: Internal error: 401 Unauthorized", "401 Unauthorized", "HTTP 401: nope", "HTTP 401",
  "Error: 401", "401: expired", "4010 things", "403 Forbidden", "HTTP 429 slow down", "502 Bad Gateway", "Error: fetch failed", "TypeError: Failed to fetch",
  "ECONNREFUSED 127.0.0.1", "connect ECONNREFUSED 401 Unauthorized", "ETIMEDOUT: 401 Unauthorized", "ENOENT: no such file", "EEXIST: file", "ERR_NETWORK x",
  "RequestError: API key not valid. Please pass a valid API key.", "API_KEY_INVALID", "something API_KEY_INVALID else", "invalid_api_key",
  'RequestError: Internal error: {"status":401}', 'body {"status": 401, "x": 1}', 'body {"status": 429, "x": 1} 401 Unauthorized',
  "Unauthorized (401)", "unauthorized ( 401 )", "http 401", "HTTP401", "not authenticated", "You are Not Authenticated.", "could not parse your authentication token",
  "Please try signing in again", "please log out and sign in again", "unauthorized_unknown", "429 Too Many Requests 401 Unauthorized", "last status: 429, 401 Unauthorized",
  "certificate is not yet valid: 401 Unauthorized", "CERT_NOT_YET_VALID", "Error: Error: 401 Unauthorized", "TypeError: 401 Unauthorized", "TypeError: HTTP 401",
  "Error invoking remote method 'x': Error: HTTP 401", "AbortError: 401", "  RequestError: HTTP 401  ", "ProviderError[ref:a/b]: 401", "Error[ref:http/401]: HTTP 401",
  "RangeError: HTTP 401", "SyntaxError: 401 Unauthorized", "connection reset", "token expired", "a 401 b", "line one\n401 Unauthorized",
  "stream disconnected before completion", "Internal error: stream disconnected 401 Unauthorized", "ÿ401 Unauthorized",
];
const cases = texts.map((text) => ({ text, auth: classifyUserError(text) === "auth" || /\bAPI key not valid\b|\bAPI_KEY_INVALID\b/u.test(text) }));
writeFileSync(resolve(import.meta.dirname, "../fixtures/acp-auth.cases.json"), `${JSON.stringify(cases, null, 1)}\n`);
console.log("cases", cases.length, "auth", cases.filter((c) => c.auth).length);
