// Adapter for the Rust workspace services (crate codebot-workspace): file explorer, git, file watching,
// the project file map and local server processes. Off unless CODEBOT_RUST_WORKSPACE is set.
//
//   CODEBOT_RUST_CORE=1 CODEBOT_RUST_WORKSPACE=1   (the sidecar must run: see flags.ts)
//
// Wiring (done by the app entry, not here):
//   const explorer = withRustExplorer(createDesktopExplorer(agents), client, { folders, gitSearchPath });
//
// Rust cannot read the agent list, so every request carries `folders` (the agent's working directory and extra
// folders, the same list `explorerScopeFolders` gives the TypeScript service) and `searchPath` (PATH for git).
import type {
  ExplorerChange,
  ExplorerCreateInput,
  ExplorerDirectory,
  ExplorerEntry,
  ExplorerFile,
  ExplorerGitCommitFiles,
  ExplorerGitCommitInput,
  ExplorerGitDiff,
  ExplorerGitDiffInput,
  ExplorerGitLog,
  ExplorerGitLogInput,
  ExplorerGitStatus,
  ExplorerGitStatusInput,
  ExplorerListInput,
  ExplorerPathInput,
  ExplorerRenameInput,
  ExplorerRoots,
  ExplorerScope,
  ExplorerWatchInput,
  ExplorerWriteInput,
  ExplorerWriteResult,
} from "@codebot/contracts/ipc";
import type { ExplorerService } from "../explorer/explorer-service";
import type { RustBridgeClient } from "./client";

const TRUE_VALUES = new Set(["1", "true", "on", "yes"]);

/** Off by default. */
export function rustWorkspaceEnabled(env: Readonly<Record<string, string | undefined>> = process.env): boolean {
  return TRUE_VALUES.has((env.CODEBOT_RUST_WORKSPACE ?? "").trim().toLowerCase());
}

export type WorkspaceRpc = Pick<RustBridgeClient, "request" | "onEvent">;

export interface RustExplorerDependencies {
  /** Folders of a scope (`explorerScopeFolders`). May throw when the agent is unknown. */
  folders: (scope: ExplorerScope) => readonly string[];
  /** PATH used to find git (`agentLaunchPath`). */
  gitSearchPath?: () => Promise<string | null>;
  /** Id this process uses as a watch subscriber. The sidecar has one client, so this is informational. */
  serverId?: string;
}

/** Params the Rust side expects: the renderer shape `{ serverId, payload }` plus `folders` and `searchPath`. */
export function explorerParams(
  payload: unknown,
  scope: ExplorerScope,
  deps: RustExplorerDependencies,
  searchPath?: string | null,
): Record<string, unknown> {
  return {
    serverId: deps.serverId ?? "local",
    payload,
    folders: deps.folders(scope),
    ...(searchPath ? { searchPath } : {}),
  };
}

/**
 * An ExplorerService whose files, git and watch calls run in Rust. `fileResponse` (the codebot-attachment
 * protocol), and `close` stay with the TypeScript service.
 */
export function withRustExplorer(base: ExplorerService, client: WorkspaceRpc, deps: RustExplorerDependencies): ExplorerService {
  const files = <Result>(method: string, input: { scope: ExplorerScope }, payload: unknown = input) =>
    client.request<Result>(method, explorerParams(payload, input.scope, deps));
  const git = async <Result>(method: string, input: { scope: ExplorerScope }) =>
    client.request<Result>(method, explorerParams(input, input.scope, deps, await deps.gitSearchPath?.()));
  const subscribers = new Map<string, () => void>();
  return {
    ...base,
    files: {
      roots: (scope: ExplorerScope) => files<ExplorerRoots>("explorer:roots", { scope }, scope),
      list: (input: ExplorerListInput) => files<ExplorerDirectory>("explorer:list", input),
      stat: (input: ExplorerPathInput) => files<ExplorerEntry | null>("explorer:stat", input),
      read: (input: ExplorerPathInput) => files<ExplorerFile>("explorer:read", input),
      write: (input: ExplorerWriteInput) => files<ExplorerWriteResult>("explorer:write", input),
      create: (input: ExplorerCreateInput) => files<ExplorerEntry>("explorer:create", input),
      rename: (input: ExplorerRenameInput) => files<ExplorerEntry>("explorer:rename", input),
      trash: async (input: ExplorerPathInput) => {
        await files("explorer:trash", input);
      },
      reveal: async (input: ExplorerPathInput) => {
        await files("explorer:reveal", input);
      },
    },
    git: {
      status: (input: ExplorerGitStatusInput) => git<ExplorerGitStatus>("explorer:git-status", input),
      log: (input: ExplorerGitLogInput) => git<ExplorerGitLog>("explorer:git-log", input),
      commitFiles: (input: ExplorerGitCommitInput) => git<ExplorerGitCommitFiles>("explorer:git-commit-files", input),
      diff: (input: ExplorerGitDiffInput) => git<ExplorerGitDiff>("explorer:git-diff", input),
    },
    async watch(subscriber: string, input: ExplorerWatchInput, notify: (change: ExplorerChange) => void) {
      subscribers.get(subscriber)?.();
      const stop = client.onEvent((event, payload) => {
        if (event !== "explorer:changed") return;
        const change = payload as ExplorerChange;
        if (change.scope.agentId === input.scope.agentId) notify(change);
      });
      subscribers.set(subscriber, stop);
      await client.request("explorer:watch", explorerParams(input, input.scope, deps));
    },
    unwatch(subscriber: string, scope: ExplorerScope): void {
      subscribers.get(subscriber)?.();
      subscribers.delete(subscriber);
      void client.request("explorer:unwatch", explorerParams(scope, scope, deps)).catch(() => undefined);
    },
    unwatchAll(subscriber: string): void {
      subscribers.get(subscriber)?.();
      subscribers.delete(subscriber);
      base.unwatchAll(subscriber);
    },
  };
}

/** Refreshes `.claude/docs/file-map.md` in Rust (`refreshFileMap`). Resolves with whether the file exists. */
export async function refreshFileMapInRust(client: WorkspaceRpc, root: string): Promise<boolean> {
  const result = await client.request<{ exists: boolean }>("workspace:file-map.refresh", { root });
  return result.exists;
}

/** The text of the file map, without writing it. */
export async function buildFileMapInRust(client: WorkspaceRpc, root: string): Promise<string> {
  return (await client.request<{ text: string }>("workspace:file-map.build", { root })).text;
}

export interface LocalServerReady {
  serverId: string;
  serverName: string;
  apiUrl: string;
  fingerprint: string;
  publicKey: string;
  ownerMemberId: string;
}

export interface LocalServerStatus {
  running: boolean;
  pid?: number;
  ready?: LocalServerReady;
  working?: unknown[];
  exitCode?: number | null;
  restartInMs?: number | null;
}

/** Local server child processes (start, stop, control commands, port helpers). */
export function createRustLocalServers(client: WorkspaceRpc) {
  return {
    start: (input: {
      id: string;
      executable: string;
      args: readonly string[];
      env: Readonly<Record<string, string>>;
      readyTimeoutMs?: number;
    }) => client.request<{ ready: LocalServerReady; pid: number | null }>("workspace:local-server.start", input),
    stop: (id: string, graceMs?: number) =>
      client.request<{ stopped: boolean }>("workspace:local-server.stop", { id, ...(graceMs === undefined ? {} : { graceMs }) }),
    send: (id: string, command: unknown) => client.request<null>("workspace:local-server.send", { id, command }),
    status: (id: string) => client.request<LocalServerStatus>("workspace:local-server.status", { id }),
    freePort: async () => (await client.request<{ port: number }>("workspace:port.free", {})).port,
    portOpen: async (port: number, timeoutMs?: number) =>
      (await client.request<{ open: boolean }>("workspace:port.open", { port, ...(timeoutMs === undefined ? {} : { timeoutMs }) })).open,
  };
}
