import { resolve } from "node:path";
import { sourceText } from "@codebot/i18n/source";
import { Deferred, Effect, Exit } from "effect";
import type { McpToolArguments } from "../../backend/mcp-probe";
import type { AcpMcpServer } from "../../backend/mcp-provider-shapes";
import { type RelayedMcpToolOutcome, type StdioMcpRelay, startStdioMcpRelay } from "../../backend/mcp-stdio-relay";
import type { ProviderClientOperationError } from "../../backend/provider-client-effects";

/**
 * The stdio MCP relays of the Rust ACP facade (flavor `relayStdioMcpServers`, OpenCode): the same steps as
 * `AcpAgentClient.#relayStdioMcpServers` in `acp-client.ts`. Each stdio server of a thread gets an HTTP relay
 * (`startStdioMcpRelay`) and goes to the host in `http` form; with `perDirectory` one relay per working folder and
 * server name is shared by the threads (a new launch replaces it). The relays live here, in TS, next to the app's own
 * MCP bridge (`LocalMcpBridge`); the Rust facade only sees the HTTP addresses.
 */
interface SharedStdioRelay {
  launch: string;
  relay: Deferred.Deferred<StdioMcpRelay, ProviderClientOperationError>;
  replaced: Deferred.Deferred<StdioMcpRelay, ProviderClientOperationError>[];
  users: number;
}

export interface RelayedServers {
  servers: readonly unknown[];
  byName: ReadonlyMap<string, StdioMcpRelay>;
  close: Effect.Effect<void>;
}

export interface StdioRelayPoolOptions {
  label: string;
  perDirectory: boolean;
  /** `{ ...process.env, ...cliPathEnvironment(cli), ...options.env, ...options.extraEnv?.() }` of the client. */
  environment: () => Record<string, string>;
  /** `#reportFailedMcpServer(cwd, name, detail)`. */
  reportFailed?: ((cwd: string, name: string, detail: string) => void) | undefined;
}

export class StdioRelayPool {
  readonly #shared = new Map<string, SharedStdioRelay>();
  readonly #options: StdioRelayPoolOptions;

  constructor(options: StdioRelayPoolOptions) {
    this.#options = options;
  }

  /** Relays the stdio servers of one thread; the others pass as they are. */
  relay(servers: readonly AcpMcpServer[], cwd: string): Effect.Effect<RelayedServers, ProviderClientOperationError> {
    const pool = this;
    return Effect.gen(function* () {
      const used: Array<{ key: string | null; entry: SharedStdioRelay }> = [];
      const close = Effect.suspend(() =>
        Effect.forEach(used.splice(0), (entry) => pool.#release(entry), { discard: true, concurrency: "unbounded" }),
      );
      const byName = new Map<string, StdioMcpRelay>();
      const relayed = yield* Effect.forEach(servers, (server) =>
        Effect.gen(function* () {
          if ("type" in server) return server;
          const key = pool.#options.perDirectory ? JSON.stringify([cwd, server.name]) : null;
          const launch = JSON.stringify([server.command, server.args, server.env, server.cwd]);
          const shared = key === null ? undefined : pool.#shared.get(key);
          const entry: SharedStdioRelay = shared ?? { launch, relay: Deferred.makeUnsafe(), replaced: [], users: 0 };
          entry.users += 1;
          used.push({ key, entry });
          if (key !== null && !shared) pool.#shared.set(key, entry);
          if (!shared || entry.launch !== launch) {
            if (shared) {
              entry.replaced.push(entry.relay);
              entry.relay = Deferred.makeUnsafe();
              entry.launch = launch;
            }
            const relay = entry.relay;
            yield* Effect.exit(
              startStdioMcpRelay({
                command: server.command,
                args: server.args,
                env: {
                  ...pool.#options.environment(),
                  ...Object.fromEntries(server.env.map(({ name, value }) => [name, value])),
                },
                cwd: server.cwd ? resolve(cwd, server.cwd) : cwd,
                onStartAbandoned: () =>
                  pool.#options.reportFailed?.(
                    cwd,
                    server.name,
                    sourceText("error.backend.mcpServerStartAbandoned", { provider: pool.#options.label }),
                  ),
              }),
            ).pipe(
              Effect.flatMap((started) => {
                if (Exit.isFailure(started) && entry.relay === relay) entry.launch = "";
                return Deferred.done(relay, started);
              }),
              Effect.uninterruptible,
            );
          }
          const relay = yield* Deferred.await(entry.relay);
          byName.set(server.name, relay);
          return {
            type: "http" as const,
            name: server.name,
            url: relay.url,
            headers: [{ name: "Authorization", value: `Bearer ${relay.token}` }],
          };
        }),
      ).pipe(Effect.onError(() => close));
      return { servers: relayed, byName, close };
    });
  }

  #release({ key, entry }: { key: string | null; entry: SharedStdioRelay }): Effect.Effect<void> {
    return Effect.suspend(() => {
      entry.users -= 1;
      if (entry.users > 0) return Effect.void;
      if (key !== null && this.#shared.get(key) === entry) this.#shared.delete(key);
      return Effect.forEach(
        [entry.relay, ...entry.replaced],
        (relay) =>
          Deferred.await(relay).pipe(
            Effect.flatMap((started) => started.close()),
            Effect.ignore,
          ),
        { discard: true, concurrency: "unbounded" },
      );
    });
  }
}

export type { McpToolArguments, RelayedMcpToolOutcome };
