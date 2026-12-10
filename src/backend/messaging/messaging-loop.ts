import type { MessagingConnectionState, MessagingPlatform } from "@codebot/contracts/ipc";
import type { DiscordEmbed } from "@codebot/contracts/signal-protocol/discord-api";
import type { Effect } from "effect";
import type { MessagingOrigin } from "../mailbox-store";
import type { MessagingConnectionRecord, MessagingLink } from "./messaging-store";
import type {
  MessagingActivity,
  MessagingAnswerFile,
  MessagingDiscordSend,
  MessagingHistory,
  MessagingHistoryScope,
  MessagingOutbound,
  MessagingPromptContext,
  MessagingSlackSend,
  MessagingTelegramSend,
  MessagingThreads,
} from "./messaging-threads";
import type {
  ConnectionIdentity,
  HistoryFilter,
  IngressAnswer,
  IngressDelivery,
  MessageTarget,
  MessagingAdapter,
  MessagingRelayAccount,
  SharedRelayIngress,
} from "./messaging-types";

/**
 * The loop of the messaging service run by the Rust core (`crates/messaging/src/service/engine`, flag
 * CODEBOT_RUST_MESSAGING): the connections that have a Rust driver run there (identify, transport, inbound messages to
 * agents, status posts, approvals, outbound posts). The TypeScript service keeps the connect flows, the overview and
 * the other connections, and answers what the loop asks of the threads, agents, credentials and store.
 * `src/main/rust-bridge/messaging-service.ts` is the app's loop.
 */
export interface MessagingLoopLive {
  state: MessagingConnectionState;
  retryAt: string | null;
  identity: ConnectionIdentity | null;
}

/**
 * What the loop asks of the app: the threads (`receive`, `stop`, the workflow mentions, `received`, `isPending`,
 * `runningOrigin`, `teammateRequest`, `awaitsTeammate`, `noteUndelivered`, and its store), the agents, the credentials.
 */
export interface MessagingLoopHost {
  threads: MessagingThreads;
  agents(): ReadonlyArray<{ id: string; name: string }>;
  respondToApproval(input: {
    requestId: string | number;
    decision: "accept" | "decline";
  }): Effect.Effect<void, unknown>;
  credentials(connectionId: string): Record<string, string> | null;
  setCredentials(connectionId: string, values: Record<string, string>): Effect.Effect<void, unknown>;
  /** Ends the relay link of a connection whose token was refused or that was removed. */
  unlink(platform: MessagingPlatform, workspaceId: string): Effect.Effect<void, unknown>;
  redactPostText(text: string): string;
  redactText(text: string): string;
  /**
   * The account of the relay ingress (`SignalIngress.relayAccount`). With it the loop runs the relay connections of
   * Slack, Discord and Telegram too, on its own relay ingress, which then carries this host's one socket (the app's
   * ingress attaches to it, with its webhook and GitHub routes); without it they stay in TypeScript.
   */
  relay?: MessagingRelayAccount | null;
}

export interface MessagingLoopFiles {
  downloadsRoot: string;
  /** The loop's own status posts file. */
  statusPath: string | null;
  /** The TypeScript service's file: the loop takes over the posts of its connections. */
  importPath: string | null;
}

type Success<T> = T extends Effect.Effect<infer A, unknown, unknown> ? A : never;

export type MessagingLoopPost = Success<ReturnType<MessagingOutbound["post"]>>;
export type MessagingLoopSend = MessagingDiscordSend | MessagingTelegramSend | MessagingSlackSend;
export type MessagingLoopSent = Success<ReturnType<MessagingOutbound["slack"]>>;
export type MessagingLoopPlaces = Success<ReturnType<MessagingOutbound["places"]>>;
export type MessagingLoopHistory = Success<ReturnType<MessagingOutbound["history"]>>;

export interface MessagingLoop {
  /** Opens the loop with the app's side. Resolves to whether it runs (a failed open leaves every connection to TS). */
  open(host: MessagingLoopHost, files: MessagingLoopFiles): Promise<boolean>;
  /** Whether a connection of this platform and mode runs in the loop. */
  runs(platform: MessagingPlatform, direct: boolean): boolean;
  start(connectionIds: readonly string[]): Promise<void>;
  startConnection(record: MessagingConnectionRecord): Promise<void>;
  stopConnection(connectionId: string): Promise<void>;
  connectionsStarted(): Promise<void>;
  reconnectAll(): void;
  stop(): Promise<void>;
  /** The live state of a connection the loop runs (null: it does not run now). */
  live(connectionId: string): MessagingLoopLive | null;
  /** A connection's adapter in the loop (settings calls: places, roles, the linked post). */
  adapter(connectionId: string, platform: MessagingPlatform): MessagingAdapter;
  activity(activity: MessagingActivity): void;
  approval(approval: unknown, executionThreadId: string): void;
  approvalResolved(requestId: string | number): void;
  places(connectionId: string): Promise<MessagingLoopPlaces>;
  history(connectionId: string, placeId: string, limit: number, filter: HistoryFilter): Promise<MessagingLoopHistory>;
  post(
    connectionId: string,
    target: MessageTarget,
    markdown: string,
    files: MessagingAnswerFile[],
    embeds: DiscordEmbed[],
  ): Promise<MessagingLoopPost>;
  send(platform: MessagingPlatform, connectionId: string, send: MessagingLoopSend): Promise<MessagingLoopSent>;
  promptContext(link: MessagingLink, origin: MessagingOrigin): Promise<MessagingPromptContext>;
  recentMessages(
    link: MessagingLink,
    scope: MessagingHistoryScope,
    limit: number,
    filter: HistoryFilter,
  ): Promise<MessagingHistory | null>;
  /** Called when the core restarted and the loop lost its connections: the service starts them again. */
  onRestart(listener: () => void): () => void;
  /** The loop's relay ingress while it runs the relay connections (it opened with a relay account); else null. */
  ingress(): SharedRelayIngress | null;
  /** A relay delivery the service routed to a connection the loop runs. */
  deliver(connectionId: string, delivery: IngressDelivery): Promise<IngressAnswer>;
}
