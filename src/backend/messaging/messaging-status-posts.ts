import { readFileSync } from "node:fs";
import { rm } from "node:fs/promises";
import { createCodeBotLogger } from "@codebot/logging";
import { Effect, Schema, Semaphore } from "effect";
import { writeJsonFileAtomically } from "../atomic-json-file";

const logger = createCodeBotLogger("messaging-status-posts");

const Target = Schema.Struct({ platformChannelId: Schema.String, replyThreadId: Schema.NullOr(Schema.String) });

const PendingFinal = Schema.Struct({
  answer: Schema.Boolean,
  text: Schema.String,
  reaction: Schema.NullOr(Schema.Literals(["done", "stopped", "failed"])),
  replacesAnswer: Schema.optional(Schema.Boolean),
});
export type PendingFinal = typeof PendingFinal.Type;

const StatusPost = Schema.Struct({
  connectionId: Schema.String,
  target: Target,
  messageId: Schema.NullOr(Schema.String),
  stopToken: Schema.NullOr(Schema.String),
  final: Schema.optional(PendingFinal),
});
export type StatusPost = typeof StatusPost.Type;

const StopButton = Schema.Struct({ linkId: Schema.String, authorId: Schema.String, connectionId: Schema.String });
export type StopButton = typeof StopButton.Type;

const StatusPostsFile = Schema.Struct({
  version: Schema.Literal(1),
  posts: Schema.Record(Schema.String, StatusPost),
  stops: Schema.Record(Schema.String, StopButton),
});
const decodeStatusPostsFile = Schema.decodeUnknownSync(StatusPostsFile);
type StatusPostsFile = typeof StatusPostsFile.Type;

/** The file at `path`, or `null` when there is none or it is damaged (logged). */
function readStatusPostsFile(path: string): StatusPostsFile | null {
  try {
    return decodeStatusPostsFile(JSON.parse(readFileSync(path, "utf8")));
  } catch (error) {
    if (!(error instanceof Error && "code" in error && error.code === "ENOENT"))
      logger.warn("The status posts of messaging conversations could not be read.");
    return null;
  }
}

export class MessagingStatusPosts {
  readonly posts = new Map<string, StatusPost>();
  readonly stops = new Map<string, StopButton>();
  readonly restored = new Set<string>();
  readonly #path: string | null;
  readonly #writes = Semaphore.makeUnsafe(1);

  constructor(path: string | null) {
    this.#path = path;
  }

  /** Reads the file and keeps the posts and stops of these connections. Returns whether the file had others. */
  load(connectionIds: ReadonlySet<string>): boolean {
    const path = this.#path;
    if (!path) return false;
    const file = readStatusPostsFile(path);
    if (!file) return false;
    let others = false;
    for (const [key, post] of Object.entries(file.posts)) {
      if (!connectionIds.has(post.connectionId)) {
        others = true;
        continue;
      }
      this.posts.set(key, post);
      this.restored.add(key);
    }
    for (const [token, stop] of Object.entries(file.stops)) {
      if (connectionIds.has(stop.connectionId)) this.stops.set(token, stop);
      else others = true;
    }
    return others;
  }

  /**
   * Takes over the posts and stops of these connections from another status posts file (the one of the Rust loop,
   * CODEBOT_RUST_MESSAGING, when it no longer runs them): the ones this file does not have yet are kept and saved
   * here, then all of them leave the other file (it is removed when nothing is left in it). Only while nothing else
   * writes the other file.
   */
  readonly adopt = Effect.fn("MessagingStatusPosts.adopt")(function* (
    this: MessagingStatusPosts,
    otherPath: string,
    connectionIds: ReadonlySet<string>,
  ) {
    if (!this.#path || otherPath === this.#path) return;
    const file = readStatusPostsFile(otherPath);
    if (!file) return;
    const posts = { ...file.posts };
    const stops = { ...file.stops };
    let taken = false;
    for (const [key, post] of Object.entries(file.posts)) {
      if (!connectionIds.has(post.connectionId)) continue;
      taken = true;
      delete posts[key];
      if (this.posts.has(key)) continue;
      this.posts.set(key, post);
      this.restored.add(key);
    }
    for (const [token, stop] of Object.entries(file.stops)) {
      if (!connectionIds.has(stop.connectionId)) continue;
      taken = true;
      delete stops[token];
      if (!this.stops.has(token)) this.stops.set(token, stop);
    }
    if (!taken) return;
    yield* this.save();
    const left = Object.keys(posts).length > 0 || Object.keys(stops).length > 0;
    const cleared: Effect.Effect<void, { operation: string }> = left
      ? writeJsonFileAtomically(otherPath, { version: 1, posts, stops }, { createDirectory: true })
      : Effect.tryPromise({ try: () => rm(otherPath, { force: true }), catch: () => ({ operation: "remove" }) });
    yield* cleared.pipe(
      Effect.catch((failure) =>
        Effect.sync(() =>
          logger.warn("The status posts of messaging conversations could not be saved.", {
            operation: failure.operation,
          }),
        ),
      ),
    );
  });

  readonly save = Effect.fn("MessagingStatusPosts.save")(function* (this: MessagingStatusPosts) {
    const path = this.#path;
    if (!path) return;
    yield* this.#writes.withPermit(
      Effect.suspend(() =>
        writeJsonFileAtomically(
          path,
          { version: 1, posts: Object.fromEntries(this.posts), stops: Object.fromEntries(this.stops) },
          { createDirectory: true },
        ),
      ).pipe(
        Effect.catch((failure) =>
          Effect.sync(() =>
            logger.warn("The status posts of messaging conversations could not be saved.", {
              operation: failure.operation,
            }),
          ),
        ),
      ),
    );
  });
}
