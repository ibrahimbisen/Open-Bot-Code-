import {
  OPENCODE_SERVER_DEFAULT_USERNAME,
  OPENCODE_SERVER_MIN_VERSION,
  type OpenCodeServerCheck,
  openCodeServerUrl,
  openCodeServerVersionSupported,
} from "@codebot/contracts/ipc";
import type { DynamicRecord } from "@codebot/contracts/runtime-values";
import { sourceText } from "@codebot/i18n/source";
import type { OpencodeCliInfo } from "./cli";
import { isRecord } from "./protocol";

export interface OpenCodeServerConnection {
  readonly url: string;
  readonly username: string;
  readonly password: string | null;
  readonly folder: string | null;
}

export type OpenCodeRemoteFailureKind = "unreachable" | "unauthorized" | "not-found" | "refused";

export class OpenCodeRemoteFailure extends Error {
  constructor(
    readonly kind: OpenCodeRemoteFailureKind,
    message: string,
    readonly status: number | null = null,
    readonly tag: string | null = null,
  ) {
    super(message);
    this.name = "OpenCodeRemoteFailure";
  }
}

type ParsedJson = DynamicRecord | readonly ParsedJson[] | string | number | boolean | null;

export interface OpenCodeRemoteEvent {
  readonly type: string;
  readonly data: DynamicRecord;
}

const REQUEST_TIMEOUT_MS = 15_000;
const MAX_ERROR_TEXT = 500;

export class OpenCodeRemoteHttp {
  readonly #url: string;
  readonly #authorization: string | null;

  constructor(connection: Pick<OpenCodeServerConnection, "url" | "username" | "password">) {
    this.#url = connection.url.replace(/\/+$/u, "");
    this.#authorization =
      connection.password === null
        ? null
        : `Basic ${Buffer.from(`${connection.username || OPENCODE_SERVER_DEFAULT_USERNAME}:${connection.password}`).toString("base64")}`;
  }

  get url(): string {
    return this.#url;
  }

  #headers(extra: Record<string, string> = {}): Record<string, string> {
    return { ...(this.#authorization ? { authorization: this.#authorization } : {}), ...extra };
  }

  async request(
    method: "GET" | "POST" | "PATCH" | "DELETE",
    path: string,
    body?: unknown,
    timeoutMs = REQUEST_TIMEOUT_MS,
  ): Promise<unknown> {
    let response: Response;
    try {
      response = await fetch(`${this.#url}${path}`, {
        method,
        headers: this.#headers(body === undefined ? {} : { "content-type": "application/json" }),
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
        signal: AbortSignal.timeout(timeoutMs),
        redirect: "error",
      });
    } catch (cause) {
      throw new OpenCodeRemoteFailure("unreachable", unreachableText(this.#url, cause));
    }
    const text = await response.text().catch(() => "");
    if (response.status === 401 || response.status === 403)
      throw new OpenCodeRemoteFailure("unauthorized", `The OpenCode server at ${this.#url} refused the password.`, 401);
    const parsed = parseJson(text);
    if (!response.ok) {
      const tag = isRecord(parsed) && typeof parsed._tag === "string" ? parsed._tag : null;
      const message =
        isRecord(parsed) && typeof parsed.message === "string"
          ? parsed.message
          : `HTTP ${response.status} ${text.slice(0, MAX_ERROR_TEXT)}`.trim();
      throw new OpenCodeRemoteFailure(
        response.status === 404 ? "not-found" : "refused",
        message.slice(0, MAX_ERROR_TEXT),
        response.status,
        tag,
      );
    }
    if (text && parsed === undefined)
      throw new OpenCodeRemoteFailure("not-found", `The server at ${this.#url} did not answer with JSON.`, 200);
    return parsed ?? null;
  }

  async openEvents(signal: AbortSignal): Promise<ReadableStreamDefaultReader<Uint8Array>> {
    let response: Response;
    try {
      response = await fetch(`${this.#url}/api/event`, {
        headers: this.#headers({ accept: "text/event-stream" }),
        signal,
        redirect: "error",
      });
    } catch (cause) {
      throw new OpenCodeRemoteFailure("unreachable", unreachableText(this.#url, cause));
    }
    if (response.status === 401 || response.status === 403)
      throw new OpenCodeRemoteFailure("unauthorized", `The OpenCode server at ${this.#url} refused the password.`, 401);
    if (!response.ok || !response.body)
      throw new OpenCodeRemoteFailure("refused", `The OpenCode event stream answered HTTP ${response.status}.`);
    return response.body.getReader();
  }
}

export async function* readServerEvents(
  reader: ReadableStreamDefaultReader<Uint8Array>,
  onActivity: () => void,
): AsyncGenerator<OpenCodeRemoteEvent> {
  const decoder = new TextDecoder();
  let buffer = "";
  let data: string[] = [];
  while (true) {
    const { value, done } = await reader.read();
    if (done) return;
    onActivity();
    buffer += decoder.decode(value, { stream: true });
    let newline = buffer.indexOf("\n");
    while (newline >= 0) {
      const line = buffer.slice(0, newline).replace(/\r$/u, "");
      buffer = buffer.slice(newline + 1);
      newline = buffer.indexOf("\n");
      if (line === "") {
        const event = data.length > 0 ? parseJson(data.join("\n")) : undefined;
        data = [];
        if (isRecord(event) && typeof event.type === "string")
          yield { type: event.type, data: isRecord(event.data) ? event.data : {} };
        continue;
      }
      if (line.startsWith("data:")) data.push(line.slice(5).replace(/^ /u, ""));
    }
  }
}

function parseJson(text: string): ParsedJson | undefined {
  if (!text) return undefined;
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
}

function unreachableText(url: string, cause: unknown): string {
  const reason =
    cause instanceof Error && cause.name === "TimeoutError"
      ? "it did not answer in time"
      : cause instanceof Error && isRecord(cause.cause) && typeof cause.cause.code === "string"
        ? cause.cause.code
        : "the connection failed";
  return `CodeBot could not reach the OpenCode server at ${url} (${reason}).`;
}

export function openCodeServerVersion(info: unknown): string | null {
  return isRecord(info) && typeof info.version === "string" ? info.version : null;
}

export async function checkOpenCodeServer(
  input: { url: string; username: string; password: string | null },
  timeoutMs = 8_000,
): Promise<OpenCodeServerCheck> {
  const url = openCodeServerUrl(input.url);
  if (!url) return { status: "invalid-url", version: null };
  const http = new OpenCodeRemoteHttp({ url, username: input.username, password: input.password });
  try {
    const version = openCodeServerVersion(await http.request("GET", "/api/info", undefined, timeoutMs));
    if (!version) return { status: "not-opencode", version: null };
    return { status: openCodeServerVersionSupported(version) ? "connected" : "outdated", version };
  } catch (error) {
    if (!(error instanceof OpenCodeRemoteFailure)) return { status: "unreachable", version: null };
    if (error.kind === "unauthorized") return { status: "unauthorized", version: null };
    if (error.kind === "unreachable") return { status: "unreachable", version: null };
    const legacy = await http.request("GET", "/global/health", undefined, timeoutMs).catch(() => null);
    const version = openCodeServerVersion(legacy);
    return version ? { status: "outdated", version } : { status: "not-opencode", version: null };
  }
}

function openCodeServerCheckFailure(check: OpenCodeServerCheck, url: string): string | null {
  switch (check.status) {
    case "connected":
      return null;
    case "invalid-url":
      return sourceText("error.provider.opencodeRemoteNoAddress");
    case "unauthorized":
      return sourceText("error.provider.opencodeRemoteUnauthorized");
    case "outdated":
      return sourceText("error.provider.opencodeRemoteOutdated", {
        version: check.version ?? "?",
        minimum: OPENCODE_SERVER_MIN_VERSION,
      });
    case "not-opencode":
      return sourceText("error.provider.opencodeRemoteNotOpenCode", { url });
    case "unreachable":
      return sourceText("error.provider.opencodeRemoteUnreachable", { url });
  }
}

export async function resolveOpenCodeServerCli(connection: OpenCodeServerConnection): Promise<OpencodeCliInfo> {
  const check = await checkOpenCodeServer(connection);
  const failure = openCodeServerCheckFailure(check, connection.url);
  if (failure !== null || check.version === null)
    throw new Error(failure ?? sourceText("error.provider.opencodeRemoteNoAddress"));
  return { executable: connection.url, version: check.version.replace(/^v/iu, "") };
}
