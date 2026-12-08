import { Effect } from "effect";
import type { MessagingAnswerFile } from "../messaging-threads";
import {
  type ConnectionIdentity,
  type ContextEntry,
  type HistoryFilter,
  type InboundFile,
  type MessageBody,
  type MessageTarget,
  type MessagingAdapter,
  MessagingAdapterError,
  MessagingConnectionError,
  type MessagingDriver,
  type MessagingDriverOptions,
  type MessagingPlaces,
  type RecentMessages,
  type StatusReaction,
} from "../messaging-types";
import type { WhatsAppAdapter } from "./whatsapp-adapter";
import { type WhatsAppCredentials, whatsAppCredentials, whatsAppDirectChat, whatsAppMention } from "./whatsapp-number";
import type { WhatsAppLibrary, WhatsAppRuntime } from "./whatsapp-runtime";

class LazyWhatsAppAdapter implements MessagingAdapter {
  readonly platform = "whatsapp" as const;
  readonly searchesHistory = true;
  readonly #runtime: WhatsAppRuntime;
  readonly #credentials: WhatsAppCredentials;
  readonly #options: MessagingDriverOptions;
  #adapter: WhatsAppAdapter | null = null;

  constructor(runtime: WhatsAppRuntime, credentials: WhatsAppCredentials, options: MessagingDriverOptions) {
    this.#runtime = runtime;
    this.#credentials = credentials;
    this.#options = options;
  }

  identify(): Effect.Effect<ConnectionIdentity, MessagingAdapterError> {
    return this.#runtime.load().pipe(
      Effect.mapError(() => new MessagingAdapterError({ cause: new MessagingConnectionError("error") })),
      Effect.flatMap((library) => this.#create(library)),
      Effect.flatMap((adapter) => adapter.identify()),
    );
  }

  post(target: MessageTarget, body: MessageBody): Effect.Effect<string, MessagingAdapterError> {
    return this.#use((adapter) => adapter.post(target, body));
  }

  edit(target: MessageTarget, messageId: string, body: MessageBody): Effect.Effect<string, MessagingAdapterError> {
    return this.#use((adapter) => adapter.edit(target, messageId, body));
  }

  remove(target: MessageTarget, messageId: string): Effect.Effect<void, MessagingAdapterError> {
    return this.#use((adapter) => adapter.remove(target, messageId));
  }

  postPrivate(target: MessageTarget, userId: string, text: string): Effect.Effect<void, MessagingAdapterError> {
    return this.#use((adapter) => adapter.postPrivate(target, userId, text));
  }

  react(
    target: MessageTarget,
    messageId: string,
    reaction: StatusReaction,
    on: boolean,
  ): Effect.Effect<void, MessagingAdapterError> {
    return this.#use((adapter) => adapter.react(target, messageId, reaction, on));
  }

  postAnswer(
    target: MessageTarget,
    markdown: string,
    replaceMessageId: string | null,
  ): Effect.Effect<string, MessagingAdapterError> {
    return this.#use((adapter) => adapter.postAnswer(target, markdown, replaceMessageId));
  }

  rememberPost(target: MessageTarget, postId: string, text: string): void {
    this.#adapter?.rememberPost(target, postId, text);
  }

  upload(
    target: MessageTarget,
    files: MessagingAnswerFile[],
  ): Effect.Effect<{ skipped: string[]; firstId: string | null }, MessagingAdapterError> {
    return this.#use((adapter) => adapter.upload(target, files));
  }

  postFileWithText(
    target: MessageTarget,
    markdown: string,
    file: MessagingAnswerFile,
  ): Effect.Effect<string | null, MessagingAdapterError> {
    return this.#use((adapter) => adapter.postFileWithText(target, markdown, file));
  }

  history(
    platformChannelId: string,
    threadKey: string,
    afterId: string | null,
    beforeId: string,
  ): Effect.Effect<ContextEntry[], MessagingAdapterError> {
    return this.#use((adapter) => adapter.history(platformChannelId, threadKey, afterId, beforeId));
  }

  recent(
    platformChannelId: string,
    threadKey: string | null,
    limit: number,
    filter?: HistoryFilter,
  ): Effect.Effect<RecentMessages, MessagingAdapterError> {
    return this.#use((adapter) => adapter.recent(platformChannelId, threadKey, limit, filter));
  }

  download(file: InboundFile, destination: string, maxBytes: number): Effect.Effect<void, MessagingAdapterError> {
    return this.#use((adapter) => adapter.download(file, destination, maxBytes));
  }

  authorName(userId: string): Effect.Effect<string, MessagingAdapterError> {
    return this.#use((adapter) => adapter.authorName(userId));
  }

  placeName(platformChannelId: string): Effect.Effect<string, MessagingAdapterError> {
    return this.#use((adapter) => adapter.placeName(platformChannelId));
  }

  places(): Effect.Effect<MessagingPlaces, MessagingAdapterError> {
    return this.#use((adapter) => adapter.places());
  }

  placeId(placeId: string): string {
    return this.#adapter?.placeId(placeId) ?? placeId;
  }

  directChat(target: MessageTarget): { userId: string; threadKey: string } | null {
    return whatsAppDirectChat(target.platformChannelId);
  }

  mention(userId: string): string {
    return whatsAppMention(userId);
  }

  #use<A>(
    call: (adapter: WhatsAppAdapter) => Effect.Effect<A, MessagingAdapterError>,
  ): Effect.Effect<A, MessagingAdapterError> {
    return this.#runtime.load().pipe(
      Effect.flatMap((library) => this.#create(library)),
      Effect.flatMap(call),
    );
  }

  #create(library: WhatsAppLibrary): Effect.Effect<WhatsAppAdapter, MessagingAdapterError> {
    return Effect.suspend(() => {
      if (!this.#adapter) {
        if (this.#options.isCurrent?.() === false)
          return Effect.fail(new MessagingAdapterError({ cause: new Error("not_connected") }));
        this.#adapter = new library.WhatsAppAdapter(this.#runtime, this.#credentials);
      }
      return Effect.succeed(this.#adapter);
    });
  }
}

export interface WhatsAppDriverOptions {
  runtime: WhatsAppRuntime;
}

export function whatsAppDriver(options: WhatsAppDriverOptions): MessagingDriver {
  const { runtime } = options;
  return {
    platform: "whatsapp",
    requiredCredential: "whatsappStoreKey",
    createAdapter(credentials, driverOptions) {
      return new LazyWhatsAppAdapter(runtime, whatsAppCredentials(credentials), driverOptions);
    },
    createTransport(credentials, identity) {
      return runtime.library.createWhatsAppTransport(runtime, whatsAppCredentials(credentials), identity);
    },
  };
}
