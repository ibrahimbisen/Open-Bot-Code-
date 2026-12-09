// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: errors carry JSON data from the Rust core (crate codebot-messaging, module host); the Rust tests pin their shapes.
// biome-ignore-all lint/plugin: the bridge request method is generic JSON in and out, like RustBridgeClient.request.
import type { MessagingPlatform } from "@codebot/contracts/ipc";
import type { Effect } from "effect";
import {
  type ConnectionIdentity,
  DiscordApiError,
  type MessagingAdapter,
  type MessagingAdapterError,
  MessagingConnectionError,
  TelegramCallError,
  WhatsAppAnswerPartlySent,
  WhatsAppRefusedError,
} from "../../backend/messaging/messaging-types";
import { SlackApiError } from "../../backend/messaging/slack/slack-web-api";
import { type RustBridgeClient, RustBridgeRpcError } from "./client";

/**
 * What the direct connections (`messaging-direct.ts`) and the service loop (`messaging-service.ts`) of the Rust core
 * share: the bridge, the error codes of `codebot_messaging::host` and their error classes, and the proxy adapter.
 */
export type DirectBridge = Pick<RustBridgeClient, "request" | "onEvent" | "onStatus">;

export type DirectPlatform = Exclude<MessagingPlatform, "whatsapp">;

/** JSON-RPC codes of `codebot_messaging::host`. */
export const ADAPTER_FAILED = -32010;
export const DIRECT_FAILED = -32011;
export const UNKNOWN_HANDLE = -32012;

export function record(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null ? (value as Record<string, unknown>) : {};
}

/** Turns an error of `messaging:conn.*` back into the error classes the TypeScript service reads. */
export function adapterCause(error: unknown): unknown {
  if (!(error instanceof RustBridgeRpcError)) return error;
  const data = record(error.data);
  if (error.code === DIRECT_FAILED) {
    const code = data.code;
    if (code === "invalid_token") return new MessagingConnectionError("invalid_token");
    if (code === "secret_storage_unavailable") return new MessagingConnectionError("secret_storage_unavailable");
    return new Error(error.message);
  }
  if (error.code !== ADAPTER_FAILED) return error;
  return adapterErrorOf(data, error.message);
}

/** The error class of `data` (`adapter_error_data` of the Rust host). */
function adapterErrorOf(data: Record<string, unknown>, message: string): unknown {
  const text = (key: string) => (typeof data[key] === "string" ? (data[key] as string) : "");
  const number = (key: string) => (typeof data[key] === "number" ? (data[key] as number) : null);
  switch (data.kind) {
    case "telegram":
      return new TelegramCallError(number("errorCode") ?? 0, text("description"), number("retryAfter"));
    case "discord":
      return new DiscordApiError(text("op"), text("code"), number("retryAfterMs") ?? undefined);
    case "slack":
      return new SlackApiError(text("method"), text("code"));
    case "connection": {
      const state = text("state");
      return new MessagingConnectionError(
        state === "invalid_token" || state === "secret_storage_unavailable" ? state : "error",
      );
    }
    case "whatsappRefused":
      return new WhatsAppRefusedError(text("code"));
    case "whatsappPartlySent":
      return new WhatsAppAnswerPartlySent(adapterErrorOf(record(data.cause), message));
    default:
      return new Error(text("message") || message);
  }
}

const OPTIONAL_OPS: Record<DirectPlatform, readonly string[]> = {
  slack: ["addEmoji", "remove", "joinPublicPlaces", "joinPlace"],
  discord: ["addEmoji", "postEmbeds", "postFileWithText", "roles"],
  telegram: ["addEmoji", "remove"],
};

/** `mention` of each platform's TypeScript adapter (it is synchronous, so it does not go to Rust). */
function mentionFor(platform: DirectPlatform): (userId: string) => string {
  if (platform === "slack") return (id) => (/^[A-Z0-9]+$/.test(id) ? `@${id}` : id);
  if (platform === "discord") return (id) => (/^[0-9]+$/.test(id) ? `<@${id}>` : id);
  return (id) => (/^[0-9]+$/u.test(id) ? `@${id}` : id);
}

export type AdapterOp = <T>(name: string, args?: Record<string, unknown>) => Effect.Effect<T, MessagingAdapterError>;

/**
 * An adapter whose calls are ops of a Rust adapter (`adapter_call` of the Rust host): `op` sends one
 * (`messaging:conn.call` for a direct connection, `messaging:service.adapter` for one the Rust loop runs).
 */
export function proxyAdapter(
  platform: DirectPlatform,
  op: AdapterOp,
  identify: () => Effect.Effect<ConnectionIdentity, MessagingAdapterError>,
): MessagingAdapter {
  const adapter: MessagingAdapter = {
    platform,
    // The Rust side runs `filteredRecent`, so the filter always goes there.
    searchesHistory: true,
    identify,
    post: (target, body) => op("post", { target, body }),
    edit: (target, messageId, body) => op("edit", { target, messageId, body }),
    postPrivate: (target, userId, text, replyHandle) =>
      op("postPrivate", { target, userId, text, ...(replyHandle ? { replyHandle } : {}) }),
    react: (target, messageId, reaction, on) => op("react", { target, messageId, reaction, on }),
    postAnswer: (target, markdown, replaceMessageId) => op("postAnswer", { target, markdown, replaceMessageId }),
    upload: (target, files) => op("upload", { target, files }),
    history: (platformChannelId, threadKey, afterId, beforeId) =>
      op("history", { platformChannelId, threadKey, afterId, beforeId }),
    recent: (platformChannelId, threadKey, limit, filter) =>
      op("recent", { platformChannelId, threadKey, limit, ...(filter ? { filter } : {}) }),
    download: (file, destination, maxBytes) => op("download", { file, destination, maxBytes }),
    authorName: (userId) => op("authorName", { userId }),
    placeName: (platformChannelId) => op("placeName", { platformChannelId }),
    places: () => op("places"),
    mention: mentionFor(platform),
  };
  const optional = OPTIONAL_OPS[platform];
  if (optional.includes("remove")) adapter.remove = (target, messageId) => op("remove", { target, messageId });
  if (optional.includes("addEmoji"))
    adapter.addEmoji = (target, messageId, emoji) => op("addEmoji", { target, messageId, emoji });
  if (optional.includes("postEmbeds"))
    adapter.postEmbeds = (target, markdown, embeds) => op("postEmbeds", { target, markdown, embeds });
  if (optional.includes("postFileWithText"))
    adapter.postFileWithText = (target, markdown, file) => op("postFileWithText", { target, markdown, file });
  if (optional.includes("roles")) adapter.roles = () => op("roles");
  if (optional.includes("joinPublicPlaces")) adapter.joinPublicPlaces = () => op("joinPublicPlaces");
  if (optional.includes("joinPlace")) adapter.joinPlace = (platformChannelId) => op("joinPlace", { platformChannelId });
  return adapter;
}
