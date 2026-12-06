import { randomUUID } from "node:crypto";
import { mkdir, readdir, rm, stat, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { chatHtmlPreviewDocument } from "@codebot/contracts/chat-preview";
import { createCodeBotLogger, toLogValue } from "@codebot/logging";
import { Effect, Result, Schema } from "effect";

const logger = createCodeBotLogger("html-browser-copies");

export const HTML_BROWSER_COPY_FOLDER = "html-previews";
const HTML_BROWSER_COPY_MAX_AGE_MS = 24 * 60 * 60 * 1000;
const HTML_BROWSER_COPY_NAME = /^html-preview-[0-9a-f-]{36}\.html$/u;

class HtmlBrowserCopyFailure extends Schema.TaggedError<HtmlBrowserCopyFailure>()("HtmlBrowserCopyFailure", {
  cause: Schema.Defect(),
}) {}

export interface HtmlBrowserCopiesDependencies {
  folder: string;
  openExternal: (url: string) => Promise<void>;
  now: () => number;
}

function attempt<Value>(run: () => Promise<Value>): Effect.Effect<Value, HtmlBrowserCopyFailure> {
  return Effect.tryPromise({ try: run, catch: (cause) => new HtmlBrowserCopyFailure({ cause }) });
}

function missingFolder(cause: unknown): boolean {
  return cause instanceof Error && "code" in cause && cause.code === "ENOENT";
}

export class HtmlBrowserCopies {
  readonly #dependencies: HtmlBrowserCopiesDependencies;

  constructor(dependencies: HtmlBrowserCopiesDependencies) {
    this.#dependencies = dependencies;
  }

  readonly open = Effect.fn("HtmlBrowserCopies.open")(function* (this: HtmlBrowserCopies, html: string) {
    const { folder, openExternal } = this.#dependencies;
    yield* this.removeOld();
    const file = join(folder, `html-preview-${randomUUID()}.html`);
    yield* attempt(async () => {
      await mkdir(folder, { recursive: true, mode: 0o700 });
      await writeFile(file, chatHtmlPreviewDocument(html), { encoding: "utf8", mode: 0o600, flag: "wx" });
    });
    yield* attempt(() => openExternal(pathToFileURL(file).href));
  });

  readonly removeOld = Effect.fn("HtmlBrowserCopies.removeOld")(function* (this: HtmlBrowserCopies) {
    const { folder, now } = this.#dependencies;
    const listed = yield* Effect.result(attempt(() => readdir(folder)));
    if (Result.isFailure(listed)) {
      if (!missingFolder(listed.failure.cause))
        logger.warn("The old HTML browser copies were not listed.", toLogValue(listed.failure.cause));
      return;
    }
    const oldest = now() - HTML_BROWSER_COPY_MAX_AGE_MS;
    for (const name of listed.success) {
      if (!HTML_BROWSER_COPY_NAME.test(name)) continue;
      const file = join(folder, name);
      const removed = yield* Effect.result(
        attempt(async () => {
          if ((await stat(file)).mtimeMs < oldest) await rm(file, { force: true });
        }),
      );
      if (Result.isFailure(removed))
        logger.warn("An old HTML browser copy was not removed.", toLogValue(removed.failure.cause));
    }
  });
}
