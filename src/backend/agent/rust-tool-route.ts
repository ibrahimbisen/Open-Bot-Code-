import { ADVANCED_FEATURE_IDS } from "@codebot/contracts/ipc";
import { createCodeBotLogger, redactText } from "@codebot/logging";
import { Cause, Effect, Exit, Result } from "effect";
import type { RememberedToolFailure, RustRuntime, ToolGate } from "../../main/rust-bridge/runtime";
import type { AgentTables } from "../agent-data/agent-tables";
import type { DynamicToolCallParams } from "../protocol";
import { advancedFeatureEnabled } from "./advanced-feature-gate";
import { browserAllowed } from "./browser-gate";
import { profileToolErrorMessage } from "./profile-tools";
import { ClientIds, HostPortServer } from "./rust-host-ports";
import type { AgentSidebar } from "./sidebar-tools";

const logger = createCodeBotLogger("rust-tool-route");

export interface RustToolPorts {
  agentForThread(threadId: string): string | null;
  redactMcp(text: string): string;
  redactMcpForAgent(text: string): string;
  sidebar: AgentSidebar | null;
  tables: AgentTables | null;
  agentIds(): Iterable<string>;
  channelIds(): Iterable<string>;
  fromRemoteMember(agentId: string, turnId: string): boolean;
  visibleToMembers(agentId: string): boolean;
  externalOrChannel(agentId: string, threadId: string): boolean;
}

export type RustToolOutcome =
  | { kind: "typescript" }
  | { kind: "answer"; answer: RememberedToolFailure["answer"]; remembered: RememberedToolFailure[] }
  | { kind: "error"; message: string }
  | { kind: "cancelled" };

export class RustToolError extends Error {
  override toString(): string {
    return this.message;
  }
}

export function toolGate(): ToolGate {
  return {
    features: Object.fromEntries(ADVANCED_FEATURE_IDS.map((feature) => [feature, advancedFeatureEnabled(feature)])),
    browser: browserAllowed(),
  };
}

function failureOf(cause: Cause.Cause<unknown>): { failure: unknown } | { defect: unknown } {
  const found = Cause.findError(cause);
  return Result.isSuccess(found) ? { failure: found.success } : { defect: Cause.squash(cause) };
}

async function settle<A>(effect: Effect.Effect<A, unknown>, text: (failure: ReturnType<typeof failureOf>) => string) {
  const exit = await Effect.runPromiseExit(effect);
  if (Exit.isSuccess(exit)) return exit.value;
  throw new Error(text(failureOf(exit.cause)));
}

function thrownText(failure: ReturnType<typeof failureOf>): string {
  return String("failure" in failure ? failure.failure : failure.defect);
}

function causeOf(value: unknown): unknown {
  return typeof value === "object" && value !== null && "cause" in value ? value.cause : value;
}

function sidebarErrorText(failure: ReturnType<typeof failureOf>): string {
  return profileToolErrorMessage("failure" in failure ? causeOf(failure.failure) : failure.defect);
}

export class RustToolRoute {
  readonly #rust: RustRuntime;
  readonly #ports: RustToolPorts;
  readonly #server: HostPortServer;
  readonly #stopServing: () => void;
  readonly #stopConnection: () => void;
  #owned: ReadonlySet<string> = new Set();
  #lost = false;
  #seq = 0;
  ready: Promise<boolean>;

  constructor(options: { rust: RustRuntime; ports: RustToolPorts }) {
    this.#rust = options.rust;
    this.#ports = options.ports;
    const ports = options.ports;
    const sidebar = ports.sidebar;
    const tables = ports.tables;
    this.#server = new HostPortServer({
      clients: new ClientIds(),
      deps: {
        conversation: { agentForThread: (threadId: string) => ports.agentForThread(threadId) },
        hooks: {
          redactMcp: (text: string) => ports.redactMcp(text),
          redactMcpForAgent: (text: string) => ports.redactMcpForAgent(text),
        },
        logging: { redactText: (text: string) => redactText(text) },
        velm: {
          fromRemoteMember: (agentId: string, turnId: string) => ports.fromRemoteMember(agentId, turnId),
          visibleToMembers: (agentId: string) => ports.visibleToMembers(agentId),
          externalOrChannel: (agentId: string, threadId: string) => ports.externalOrChannel(agentId, threadId),
        },
        ids: { agents: () => [...ports.agentIds()], channels: () => [...ports.channelIds()] },
        ...(sidebar
          ? {
              sidebar: {
                getSnapshot: () => sidebar.getSnapshot(),
                mutate: (action: Parameters<AgentSidebar["mutate"]>[0], ids: readonly string[]) =>
                  settle(sidebar.mutate(action, new Set(ids)), sidebarErrorText),
              },
            }
          : {}),
        ...(tables
          ? {
              tables: {
                list: () => settle(tables.list(), thrownText),
                query: (sql: string, params: Parameters<AgentTables["query"]>[1]) =>
                  settle(tables.query(sql, params), thrownText),
                execute: (agentId: string, sql: string, params: Parameters<AgentTables["execute"]>[2]) =>
                  settle(tables.execute(agentId, sql, params), thrownText),
                remove: (agentId: string, name: string) => settle(tables.remove(agentId, name), thrownText),
              },
            }
          : {}),
      },
    });
    this.#stopServing = this.#rust.serveHost("tools", (call) => this.#server.handle(call));
    this.#stopConnection = this.#rust.onConnection((event) => {
      if (event === "lost") {
        if (!this.#lost) logger.warn("The Rust runtime is gone; CodeBot tools run in the app until it is back.");
        this.#lost = true;
      } else {
        this.ready = this.#list();
      }
    });
    this.ready = this.#list();
  }

  async #list(): Promise<boolean> {
    try {
      const listed = await this.#rust.tools.list();
      this.#owned = new Set(listed.tools);
      this.#lost = false;
      logger.info("The Rust tool router answers CodeBot tools.", { tools: listed.tools.length });
      return true;
    } catch (error) {
      this.#owned = new Set();
      logger.warn("The Rust tool router did not start; CodeBot tools run in the app.", { error });
      return false;
    }
  }

  owns(tool: string): boolean {
    return !this.#lost && this.#owned.has(tool);
  }

  async call(params: DynamicToolCallParams, signal?: AbortSignal): Promise<RustToolOutcome> {
    this.#seq += 1;
    const id = `tool-${this.#seq}`;
    const close = this.#server.open(id, null);
    const cancel = () => {
      this.#rust.tools.cancel(id).catch(() => undefined);
    };
    signal?.addEventListener("abort", cancel, { once: true });
    try {
      const reply = await this.#rust.tools.call({
        id,
        call: { ...params },
        agentId: this.#ports.agentForThread(params.threadId),
        gate: toolGate(),
        sidebar: this.#ports.sidebar !== null,
        tables: this.#ports.tables !== null,
      });
      switch (reply.outcome) {
        case "notHandled":
          return { kind: "typescript" };
        case "cancelled":
          return { kind: "cancelled" };
        case "answer":
          return { kind: "answer", answer: reply.answer, remembered: reply.remembered };
        case "error":
          return { kind: "error", message: reply.message };
      }
    } catch (error) {
      const reason = error instanceof Error ? error.message : String(error);
      logger.warn("The Rust tool router did not answer a tool call.", { tool: params.tool, error: reason });
      return { kind: "error", message: `Error: The Rust tool router did not answer: ${reason}` };
    } finally {
      signal?.removeEventListener("abort", cancel);
      close();
    }
  }

  close(): void {
    this.#stopServing();
    this.#stopConnection();
    this.#owned = new Set();
  }
}
