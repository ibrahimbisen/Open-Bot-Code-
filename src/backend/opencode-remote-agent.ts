import { randomUUID } from "node:crypto";
import {
  type Agent,
  AgentSideConnection,
  type CancelNotification,
  type CloseSessionRequest,
  type ContentBlock,
  type DeleteSessionRequest,
  type InitializeResponse,
  type ListSessionsResponse,
  type LoadSessionRequest,
  type LoadSessionResponse,
  type NewSessionRequest,
  type NewSessionResponse,
  type PromptRequest,
  type PromptResponse,
  RequestError,
  type ResumeSessionRequest,
  type ResumeSessionResponse,
  type SessionUpdate,
  type Stream,
  type ToolCallContent,
  type ToolKind,
} from "@agentclientprotocol/sdk";
import type { DynamicRecord } from "@codebot/contracts/runtime-values";
import { createCodeBotLogger } from "@codebot/logging";
import {
  type OpenCodeRemoteEvent,
  OpenCodeRemoteFailure,
  type OpenCodeRemoteHttp,
  type OpenCodeServerConnection,
  openCodeServerVersion,
  readServerEvents,
} from "./opencode-remote-server";
import { isRecord } from "./protocol";

const logger = createCodeBotLogger("opencode-remote");

export const OPENCODE_REMOTE_LOST = "RemoteServerLost";
export const OPENCODE_REMOTE_UNAUTHORIZED = "RemoteUnauthorized";
const OPENCODE_REMOTE_OUTDATED = "RemoteOutdated";

const MODEL_CACHE_MS = 30_000;
const MODEL_LIST_RETRIES = 6;
const MODEL_LIST_RETRY_MS = 500;
const STREAM_OPEN_TIMEOUT_MS = 15_000;
const SILENCE_PROBE_MS = 45_000;
const WATCH_INTERVAL_MS = 10_000;
const PROBE_TIMEOUT_MS = 10_000;
const CANCEL_SETTLE_MS = 5_000;

const SESSION_PERMISSIONS = [
  { action: "shell", resource: "*", effect: "ask" },
  { action: "edit", resource: "*", effect: "ask" },
  { action: "question", resource: "*", effect: "deny" },
] as const;

const TOOL_ALIASES: ReadonlyMap<string, string> = new Map([
  ["bash", "shell"],
  ["task", "subagent"],
  ["apply_patch", "patch"],
]);

interface RemoteModel {
  readonly id: string;
  readonly modelId: string;
  readonly providerId: string;
  readonly name: string;
  readonly variants: readonly string[];
  readonly context: number | null;
}

interface ModelChoice {
  readonly providerID: string;
  readonly id: string;
  readonly variant?: string;
}

interface RemoteTurn {
  readonly done: Promise<PromptResponse>;
  settle(result: PromptResponse): void;
  fail(error: RequestError): void;
  cancelled: boolean;
}

interface RemoteSession {
  readonly id: string;
  created: boolean;
  model: ModelChoice | null;
  turn: RemoteTurn | null;
  readonly tools: Map<string, string>;
}

interface ModelSetup {
  readonly models: {
    readonly availableModels: Array<{ modelId: string; name: string; _meta: DynamicRecord }>;
    readonly currentModelId: string | null;
  };
}

function remoteError(errorName: string, message: string): RequestError {
  return new RequestError(-32603, `Internal error: ${message}`, { errorName, message });
}

function failureError(error: unknown): RequestError {
  if (error instanceof RequestError) return error;
  if (error instanceof OpenCodeRemoteFailure) {
    if (error.kind === "unauthorized") return remoteError(OPENCODE_REMOTE_UNAUTHORIZED, error.message);
    if (error.kind === "unreachable") return remoteError(OPENCODE_REMOTE_LOST, error.message);
    return remoteError(error.tag ?? "provider.unknown", error.message);
  }
  return remoteError(OPENCODE_REMOTE_LOST, error instanceof Error ? error.message : String(error));
}

function toolName(name: string): string {
  const lower = name.toLowerCase();
  return TOOL_ALIASES.get(lower) ?? lower;
}

function toolKind(
  name: string,
): Extract<ToolKind, "read" | "edit" | "search" | "execute" | "think" | "fetch" | "other"> {
  switch (toolName(name)) {
    case "shell":
      return "execute";
    case "webfetch":
      return "fetch";
    case "edit":
    case "patch":
    case "write":
      return "edit";
    case "grep":
    case "glob":
      return "search";
    case "read":
      return "read";
    case "subagent":
      return "think";
    default:
      return "other";
  }
}

function textOf(value: unknown): string | undefined {
  return typeof value === "string" && value ? value : undefined;
}

function toolTitle(name: string, input: DynamicRecord): string {
  if (toolName(name) === "shell") return textOf(input.command) ?? textOf(input.cmd) ?? name;
  return (
    textOf(input.description) ??
    textOf(input.path) ??
    textOf(input.filePath) ??
    textOf(input.pattern) ??
    textOf(input.url) ??
    textOf(input.query) ??
    name
  );
}

function toolContent(content: unknown): ToolCallContent[] {
  if (!Array.isArray(content)) return [];
  return content.flatMap((part): ToolCallContent[] => {
    if (!isRecord(part)) return [];
    if (part.type === "text" && typeof part.text === "string")
      return [{ type: "content", content: { type: "text", text: part.text } }];
    const match = typeof part.uri === "string" ? /^data:(image\/[^;,]+)(?:;[^,]*)*;base64,(.*)$/u.exec(part.uri) : null;
    if (!match?.[1] || match[2] === undefined) return [];
    return [{ type: "content", content: { type: "image", mimeType: match[1], data: match[2] } }];
  });
}

function promptInput(prompt: readonly ContentBlock[]): {
  text: string;
  files: Array<{ uri: string; name: string }>;
} {
  const texts: string[] = [];
  const files: Array<{ uri: string; name: string }> = [];
  for (const block of prompt) {
    if (block.type === "text") texts.push(block.text);
    else if (block.type === "image")
      files.push({ uri: `data:${block.mimeType};base64,${block.data}`, name: `image-${files.length + 1}` });
    else if (block.type === "resource_link") texts.push(`[${block.name}](${block.uri})`);
    else if (block.type === "resource" && "text" in block.resource)
      texts.push(`<file uri="${block.resource.uri}">\n${block.resource.text}\n</file>`);
  }
  return { text: texts.join("\n\n"), files };
}

function totalTokens(tokens: unknown): number {
  if (!isRecord(tokens)) return 0;
  const count = (value: unknown) => (typeof value === "number" && Number.isFinite(value) ? value : 0);
  const cache = isRecord(tokens.cache) ? tokens.cache : {};
  return count(tokens.input) + count(tokens.output) + count(tokens.reasoning) + count(cache.read) + count(cache.write);
}

function newTurn(): RemoteTurn {
  let settle: (result: PromptResponse) => void = () => undefined;
  let fail: (error: RequestError) => void = () => undefined;
  const done = new Promise<PromptResponse>((resolve, reject) => {
    settle = resolve;
    fail = reject;
  });
  return { done, settle, fail, cancelled: false };
}

class OpenCodeRemoteAgent implements Agent {
  readonly #connection: AgentSideConnection;
  readonly #http: OpenCodeRemoteHttp;
  readonly #folder: string | null;
  readonly #sessions = new Map<string, RemoteSession>();
  readonly #children = new Map<string, string>();
  #models: { at: number; list: RemoteModel[]; defaultId: string | null } | null = null;
  #stream: { abort: AbortController; ready: Promise<void> } | null = null;
  #lastActivityAt = Date.now();
  #watch: ReturnType<typeof setInterval> | null = null;
  #closed = false;

  constructor(connection: AgentSideConnection, http: OpenCodeRemoteHttp, folder: string | null) {
    this.#connection = connection;
    this.#http = http;
    this.#folder = folder;
  }

  async initialize(): Promise<InitializeResponse> {
    const info = await this.#http.request("GET", "/api/info").catch((error: unknown) => {
      if (error instanceof OpenCodeRemoteFailure && (error.kind === "not-found" || error.kind === "refused"))
        throw remoteError(OPENCODE_REMOTE_OUTDATED, error.message);
      throw failureError(error);
    });
    const version = openCodeServerVersion(info);
    return {
      protocolVersion: 1,
      agentCapabilities: {
        loadSession: true,
        promptCapabilities: { image: true, embeddedContext: true },
        sessionCapabilities: { close: {}, delete: {}, list: {} },
      },
      authMethods: [],
      agentInfo: { name: "opencode", version: version ?? "unknown" },
      _meta: { steering: { supported: true } },
    };
  }

  async authenticate(): Promise<void> {}

  async newSession(_params: NewSessionRequest): Promise<NewSessionResponse> {
    const setup = await this.#modelSetup(null);
    const sessionId = `ses_codebot${randomUUID().replaceAll("-", "")}`;
    this.#sessions.set(sessionId, {
      id: sessionId,
      created: false,
      model: this.#choice(setup.models.currentModelId),
      turn: null,
      tools: new Map(),
    });
    const response: NewSessionResponse & ModelSetup = { sessionId, ...setup };
    return response;
  }

  async loadSession(params: LoadSessionRequest): Promise<LoadSessionResponse> {
    const response: LoadSessionResponse & ModelSetup = await this.#restore(params.sessionId);
    return response;
  }

  async resumeSession(params: ResumeSessionRequest): Promise<ResumeSessionResponse> {
    const response: ResumeSessionResponse & ModelSetup = await this.#restore(params.sessionId);
    return response;
  }

  async listSessions(): Promise<ListSessionsResponse> {
    return { sessions: [] };
  }

  async closeSession(params: CloseSessionRequest): Promise<void> {
    const session = this.#sessions.get(params.sessionId);
    if (session?.turn) return;
    this.#sessions.delete(params.sessionId);
  }

  async deleteSession(params: DeleteSessionRequest): Promise<void> {
    const session = this.#sessions.get(params.sessionId);
    this.#sessions.delete(params.sessionId);
    if (!session?.created) return;
    await this.#http
      .request("DELETE", `/api/session/${encodeURIComponent(params.sessionId)}`)
      .catch((error: unknown) => {
        if (!(error instanceof OpenCodeRemoteFailure && error.kind === "not-found")) throw failureError(error);
      });
  }

  async prompt(params: PromptRequest): Promise<PromptResponse> {
    const session = this.#require(params.sessionId);
    if (session.turn) throw new RequestError(-32603, "Internal error: the session already runs a turn.");
    await this.#openStream();
    await this.#create(session);
    const turn = newTurn();
    session.turn = turn;
    this.#startWatch();
    const input = promptInput(params.prompt);
    try {
      await this.#http.request("POST", `/api/session/${encodeURIComponent(session.id)}/prompt`, {
        text: input.text,
        ...(input.files.length > 0 ? { files: input.files } : {}),
      });
    } catch (error) {
      if (session.turn === turn) session.turn = null;
      throw failureError(error);
    }
    try {
      return await turn.done;
    } finally {
      if (session.turn === turn) session.turn = null;
    }
  }

  async cancel(params: CancelNotification): Promise<void> {
    const session = this.#sessions.get(params.sessionId);
    const turn = session?.turn;
    if (!session || !turn) return;
    turn.cancelled = true;
    await this.#http
      .request("POST", `/api/session/${encodeURIComponent(session.id)}/interrupt`)
      .catch((error: unknown) =>
        logger.warn("CodeBot could not stop an OpenCode server turn.", { error: String(error) }),
      );
    setTimeout(() => turn.settle({ stopReason: "cancelled" }), CANCEL_SETTLE_MS).unref();
  }

  async extMethod(method: string, params: DynamicRecord): Promise<DynamicRecord> {
    const sessionId = typeof params.sessionId === "string" ? params.sessionId : "";
    if (method === "session/set_model") {
      const session = this.#require(sessionId);
      const meta = isRecord(params._meta) ? params._meta : {};
      const modelId = typeof params.modelId === "string" ? params.modelId : "";
      const choice = this.#choice(modelId, typeof meta.reasoningEffort === "string" ? meta.reasoningEffort : null);
      if (!choice) throw RequestError.invalidParams({ modelId }, `unknown model: ${modelId}`);
      session.model = choice;
      if (session.created)
        await this.#http
          .request("POST", `/api/session/${encodeURIComponent(session.id)}/model`, { model: choice })
          .catch((error: unknown) => {
            throw failureError(error);
          });
      return {};
    }
    if (method === "_session/steering") {
      const session = this.#require(sessionId);
      if (!session.turn) return { outcome: "promptRequired", reason: "noRunningTurn" };
      const input = promptInput(Array.isArray(params.prompt) ? params.prompt : []);
      await this.#http
        .request("POST", `/api/session/${encodeURIComponent(session.id)}/prompt`, {
          text: input.text,
          ...(input.files.length > 0 ? { files: input.files } : {}),
          delivery: "steer",
        })
        .catch((error: unknown) => {
          throw failureError(error);
        });
      return { outcome: "injected" };
    }
    throw RequestError.methodNotFound(method);
  }

  close(): void {
    this.#closed = true;
    this.#stream?.abort.abort();
    this.#stream = null;
    this.#stopWatch();
    for (const session of this.#sessions.values())
      session.turn?.fail(remoteError(OPENCODE_REMOTE_LOST, "The OpenCode server connection was closed."));
  }

  #require(sessionId: string): RemoteSession {
    const session = this.#sessions.get(sessionId);
    if (!session) throw RequestError.invalidParams({ sessionId }, `session not found: ${sessionId}`);
    return session;
  }

  async #restore(sessionId: string): Promise<ModelSetup> {
    const known = this.#sessions.get(sessionId);
    if (known && !known.created) return this.#modelSetup(known.model);
    let info: unknown;
    try {
      info = await this.#http.request("GET", `/api/session/${encodeURIComponent(sessionId)}`);
    } catch (error) {
      if (error instanceof OpenCodeRemoteFailure && error.kind === "not-found") {
        this.#sessions.delete(sessionId);
        throw RequestError.invalidParams({ sessionId }, `session not found: ${sessionId}`);
      }
      throw failureError(error);
    }
    const data = isRecord(info) && isRecord(info.data) ? info.data : {};
    const model = isRecord(data.model) ? data.model : null;
    const choice: ModelChoice | null =
      model && typeof model.providerID === "string" && typeof model.id === "string"
        ? {
            providerID: model.providerID,
            id: model.id,
            ...(typeof model.variant === "string" && model.variant !== "default" ? { variant: model.variant } : {}),
          }
        : (known?.model ?? null);
    this.#sessions.set(sessionId, {
      id: sessionId,
      created: true,
      model: choice,
      turn: known?.turn ?? null,
      tools: known?.tools ?? new Map(),
    });
    return this.#modelSetup(choice);
  }

  async #create(session: RemoteSession): Promise<void> {
    if (session.created) return;
    try {
      await this.#http.request("POST", "/api/session", {
        id: session.id,
        ...(session.model ? { model: session.model } : {}),
        ...(this.#folder ? { location: { directory: this.#folder } } : {}),
        permissions: SESSION_PERMISSIONS,
      });
    } catch (error) {
      throw failureError(error);
    }
    session.created = true;
  }

  async #listModels(): Promise<{ list: RemoteModel[]; defaultId: string | null }> {
    if (this.#models && Date.now() - this.#models.at < MODEL_CACHE_MS) return this.#models;
    let list: RemoteModel[] = [];
    for (let attempt = 0; attempt < MODEL_LIST_RETRIES && list.length === 0; attempt += 1) {
      if (attempt > 0) await new Promise((resolve) => setTimeout(resolve, MODEL_LIST_RETRY_MS));
      const response = await this.#http.request("GET", "/api/model").catch((error: unknown) => {
        throw failureError(error);
      });
      list = (isRecord(response) && Array.isArray(response.data) ? response.data : []).flatMap(
        (entry): RemoteModel[] => {
          if (!isRecord(entry) || typeof entry.id !== "string" || typeof entry.providerID !== "string") return [];
          if (entry.enabled === false || (typeof entry.type === "string" && entry.type !== "chat")) return [];
          const limit = isRecord(entry.limit) && typeof entry.limit.context === "number" ? entry.limit.context : null;
          return [
            {
              id: `${entry.providerID}/${entry.id}`,
              modelId: entry.id,
              providerId: entry.providerID,
              name: typeof entry.name === "string" && entry.name ? entry.name : entry.id,
              variants: Array.isArray(entry.variants)
                ? entry.variants.flatMap((variant) =>
                    isRecord(variant) && typeof variant.id === "string" ? [variant.id] : [],
                  )
                : [],
              context: limit,
            },
          ];
        },
      );
    }
    const fallback = await this.#http.request("GET", "/api/model/default").catch(() => null);
    const data = isRecord(fallback) && isRecord(fallback.data) ? fallback.data : null;
    const defaultId =
      data && typeof data.providerID === "string" && typeof data.id === "string"
        ? `${data.providerID}/${data.id}`
        : (list[0]?.id ?? null);
    this.#models = { at: Date.now(), list, defaultId };
    return this.#models;
  }

  async #modelSetup(current: ModelChoice | null): Promise<ModelSetup> {
    const { list, defaultId } = await this.#listModels();
    return {
      models: {
        availableModels: list.map((model) => ({
          modelId: model.id,
          name: model.name,
          _meta:
            model.variants.length > 0
              ? { reasoningEfforts: model.variants.map((value) => ({ value })) }
              : { supportsReasoningEffort: false },
        })),
        currentModelId: current ? `${current.providerID}/${current.id}` : defaultId,
      },
    };
  }

  #choice(modelId: string | null, effort: string | null = null): ModelChoice | null {
    if (!modelId) return null;
    const separator = modelId.indexOf("/");
    if (separator <= 0) return null;
    const providerID = modelId.slice(0, separator);
    const id = modelId.slice(separator + 1);
    const model = this.#models?.list.find((candidate) => candidate.id === modelId);
    const variant = effort
      ? model?.variants.find((candidate) => candidate.toLowerCase() === effort.toLowerCase())
      : undefined;
    return variant ? { providerID, id, variant } : { providerID, id };
  }

  #openStream(): Promise<void> {
    if (this.#stream) return this.#stream.ready;
    if (this.#closed)
      return Promise.reject(remoteError(OPENCODE_REMOTE_LOST, "The OpenCode server connection was closed."));
    const abort = new AbortController();
    let opened: () => void = () => undefined;
    let refused: (error: RequestError) => void = () => undefined;
    const ready = new Promise<void>((resolve, reject) => {
      opened = resolve;
      refused = reject;
    });
    const stream = { abort, ready };
    this.#stream = stream;
    const timer = setTimeout(() => {
      refused(remoteError(OPENCODE_REMOTE_LOST, `The OpenCode server at ${this.#http.url} sent no events in time.`));
      abort.abort();
    }, STREAM_OPEN_TIMEOUT_MS);
    void (async () => {
      let reason: RequestError | null = null;
      try {
        const reader = await this.#http.openEvents(abort.signal);
        for await (const event of readServerEvents(reader, () => {
          this.#lastActivityAt = Date.now();
        })) {
          if (event.type === "server.connected") {
            clearTimeout(timer);
            opened();
            continue;
          }
          await this.#handle(event);
        }
        reason = remoteError(OPENCODE_REMOTE_LOST, `The OpenCode server at ${this.#http.url} closed the connection.`);
      } catch (error) {
        reason = abort.signal.aborted && this.#closed ? null : failureError(error);
      } finally {
        clearTimeout(timer);
        if (this.#stream === stream) this.#stream = null;
        if (reason) {
          refused(reason);
          this.#failTurns(reason);
        }
      }
    })();
    return ready;
  }

  #failTurns(reason: RequestError): void {
    for (const session of this.#sessions.values()) {
      const turn = session.turn;
      if (!turn) continue;
      if (turn.cancelled) turn.settle({ stopReason: "cancelled" });
      else turn.fail(reason);
    }
    this.#stopWatch();
  }

  #startWatch(): void {
    if (this.#watch) return;
    this.#watch = setInterval(() => void this.#probe(), WATCH_INTERVAL_MS);
    this.#watch.unref();
  }

  #stopWatch(): void {
    if (!this.#watch) return;
    clearInterval(this.#watch);
    this.#watch = null;
  }

  async #probe(): Promise<void> {
    if (![...this.#sessions.values()].some((session) => session.turn)) {
      this.#stopWatch();
      return;
    }
    if (Date.now() - this.#lastActivityAt < SILENCE_PROBE_MS) return;
    try {
      await this.#http.request("GET", "/api/info", undefined, PROBE_TIMEOUT_MS);
      this.#lastActivityAt = Date.now();
    } catch (error) {
      const reason = failureError(error);
      this.#stream?.abort.abort();
      this.#stream = null;
      this.#failTurns(reason);
    }
  }

  #sessionOf(sessionId: unknown): RemoteSession | null {
    if (typeof sessionId !== "string") return null;
    return this.#sessions.get(sessionId) ?? null;
  }

  async #update(sessionId: string, update: SessionUpdate): Promise<void> {
    await this.#connection.sessionUpdate({ sessionId, update }).catch((error: unknown) => {
      logger.warn("CodeBot could not pass on an OpenCode server update.", { error: String(error) });
    });
  }

  async #handle(event: OpenCodeRemoteEvent): Promise<void> {
    const data = event.data;
    if (event.type === "session.created") {
      const parent = typeof data.parentID === "string" ? data.parentID : null;
      const child = typeof data.sessionID === "string" ? data.sessionID : null;
      if (parent && child && (this.#sessions.has(parent) || this.#children.has(parent)))
        this.#children.set(child, this.#children.get(parent) ?? parent);
      return;
    }
    if (event.type === "permission.asked") {
      void this.#askPermission(data);
      return;
    }
    const session = this.#sessionOf(data.sessionID);
    if (!session) return;
    const id = session.id;
    switch (event.type) {
      case "session.text.delta":
        if (typeof data.delta === "string" && data.delta)
          await this.#update(id, {
            sessionUpdate: "agent_message_chunk",
            messageId: String(data.assistantMessageID ?? ""),
            content: { type: "text", text: data.delta },
          });
        return;
      case "session.reasoning.delta":
        if (typeof data.delta === "string" && data.delta)
          await this.#update(id, {
            sessionUpdate: "agent_thought_chunk",
            messageId: `${String(data.assistantMessageID ?? "")}:${String(data.ordinal ?? 0)}`,
            content: { type: "text", text: data.delta },
          });
        return;
      case "session.tool.input.started": {
        const callId = String(data.id ?? "");
        const name = typeof data.name === "string" ? data.name : "tool";
        session.tools.set(callId, name);
        await this.#update(id, {
          sessionUpdate: "tool_call",
          toolCallId: callId,
          title: name,
          kind: toolKind(name),
          status: "pending",
          rawInput: {},
        });
        return;
      }
      case "session.tool.called": {
        const callId = String(data.id ?? "");
        const name = session.tools.get(callId) ?? "tool";
        const input = isRecord(data.input) ? data.input : {};
        await this.#update(id, {
          sessionUpdate: "tool_call_update",
          toolCallId: callId,
          status: "in_progress",
          kind: toolKind(name),
          title: toolTitle(name, input),
          rawInput: input,
        });
        return;
      }
      case "session.tool.success": {
        const callId = String(data.id ?? "");
        session.tools.delete(callId);
        await this.#update(id, {
          sessionUpdate: "tool_call_update",
          toolCallId: callId,
          status: "completed",
          content: toolContent(data.content),
          rawOutput: isRecord(data.metadata) ? { metadata: data.metadata } : {},
        });
        return;
      }
      case "session.tool.failed": {
        const callId = String(data.id ?? "");
        session.tools.delete(callId);
        const error = isRecord(data.error) && typeof data.error.message === "string" ? data.error.message : "";
        await this.#update(id, {
          sessionUpdate: "tool_call_update",
          toolCallId: callId,
          status: "failed",
          content: [...toolContent(data.content), { type: "content", content: { type: "text", text: error } }],
          rawOutput: { ...(isRecord(data.metadata) ? { metadata: data.metadata } : {}), error },
        });
        return;
      }
      case "session.step.ended": {
        const model = this.#models?.list.find(
          (candidate) => candidate.providerId === session.model?.providerID && candidate.modelId === session.model?.id,
        );
        const used = totalTokens(data.tokens);
        if (model?.context && used > 0)
          await this.#update(id, {
            sessionUpdate: "usage_update",
            used,
            size: model.context,
            ...(typeof data.cost === "number" ? { cost: { amount: data.cost, currency: "USD" } } : {}),
          });
        return;
      }
      case "session.retry.scheduled":
        await this.#update(id, {
          sessionUpdate: "session_info_update",
          _meta: {
            "opencode/retry": {
              attempt: data.attempt,
              nextRetryAt: typeof data.at === "number" ? new Date(data.at).toISOString() : null,
              error: data.error,
            },
          },
        });
        return;
      case "session.execution.succeeded":
        session.turn?.settle({ stopReason: session.turn.cancelled ? "cancelled" : "end_turn" });
        return;
      case "session.execution.interrupted":
        session.turn?.settle({ stopReason: "cancelled" });
        return;
      case "session.execution.failed": {
        const turn = session.turn;
        if (!turn) return;
        if (turn.cancelled) {
          turn.settle({ stopReason: "cancelled" });
          return;
        }
        const error = isRecord(data.error) ? data.error : {};
        const type = typeof error.type === "string" ? error.type : "provider.unknown";
        const message = typeof error.message === "string" ? error.message : type;
        turn.fail(
          type === "provider.auth"
            ? new RequestError(-32000, `Authentication required: ${message}`, { errorName: type, message })
            : remoteError(type, message),
        );
        return;
      }
      default:
        return;
    }
  }

  async #askPermission(data: DynamicRecord): Promise<void> {
    const asked = typeof data.sessionID === "string" ? data.sessionID : null;
    const owner = asked ? (this.#sessions.has(asked) ? asked : this.#children.get(asked)) : undefined;
    const requestId = typeof data.id === "string" ? data.id : null;
    if (!asked || !owner || !requestId) return;
    const session = this.#sessions.get(owner);
    const source = isRecord(data.source) ? data.source : {};
    const callId = typeof source.id === "string" ? source.id : requestId;
    const action = typeof data.action === "string" ? data.action : "tool";
    const resources = Array.isArray(data.resources) ? data.resources.filter((item) => typeof item === "string") : [];
    const name = session?.tools.get(callId) ?? action;
    const saves = Array.isArray(data.save) && data.save.length > 0;
    let decision: "once" | "always" | "reject" = "reject";
    try {
      const answer = await this.#connection.requestPermission({
        sessionId: owner,
        toolCall: {
          toolCallId: callId,
          title: resources.length > 0 ? `${action}: ${resources.join(", ")}` : action,
          kind: toolKind(name),
          status: "pending",
          rawInput: { action, resources },
        },
        options: [
          { optionId: "once", kind: "allow_once", name: "Allow once" },
          ...(saves ? [{ optionId: "always", kind: "allow_always" as const, name: "Always allow" }] : []),
          { optionId: "reject", kind: "reject_once", name: "Reject" },
        ],
      });
      if (
        answer.outcome.outcome === "selected" &&
        (answer.outcome.optionId === "once" || answer.outcome.optionId === "always")
      )
        decision = answer.outcome.optionId;
    } catch (error) {
      logger.warn("CodeBot could not ask about an OpenCode server permission.", { error: String(error) });
    }
    await this.#http
      .request("POST", `/api/session/${encodeURIComponent(asked)}/permission/${encodeURIComponent(requestId)}/reply`, {
        decision,
      })
      .catch((error: unknown) =>
        logger.warn("CodeBot could not answer an OpenCode server permission.", { error: String(error) }),
      );
  }
}

export function startOpenCodeRemoteAgent(
  stream: Stream,
  http: OpenCodeRemoteHttp,
  connection: Pick<OpenCodeServerConnection, "folder">,
): { close(): void } {
  let agent: OpenCodeRemoteAgent | null = null;
  new AgentSideConnection((side) => {
    agent = new OpenCodeRemoteAgent(side, http, connection.folder);
    return agent;
  }, stream);
  return {
    close: () => agent?.close(),
  };
}
