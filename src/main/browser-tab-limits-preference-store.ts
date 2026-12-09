import { type BrowserTabLimits, DEFAULT_BROWSER_TAB_LIMITS, decodeBrowserTabLimits } from "@codebot/contracts/ipc";
import { isDynamicRecord } from "@codebot/contracts/runtime-values";
import { Effect, Result, Semaphore } from "effect";
import { isMissingFileError } from "../backend/file-errors";
import { type PreferenceFileFailure, readPreferenceFile, writePreferenceFile } from "./preference-file";

export class BrowserTabLimitsPreferenceStore {
  readonly #path: string;
  #limits: BrowserTabLimits = { ...DEFAULT_BROWSER_TAB_LIMITS };
  readonly #writes = Semaphore.makeUnsafe(1);

  constructor(path: string) {
    this.#path = path;
  }

  load(): Effect.Effect<void, PreferenceFileFailure> {
    return Effect.gen({ self: this }, function* () {
      const loaded = yield* Effect.result(readPreferenceFile(this.#path, savedLimits));
      if (Result.isSuccess(loaded)) {
        if (loaded.success) this.#limits = loaded.success;
      } else if (!isMissingFileError(loaded.failure.cause) && !(loaded.failure.cause instanceof SyntaxError))
        return yield* loaded.failure;
    });
  }

  get(): BrowserTabLimits {
    return { ...this.#limits };
  }

  readonly set = Effect.fn("BrowserTabLimitsPreference.set")(function* (
    this: BrowserTabLimitsPreferenceStore,
    { tabsPerAgent, closeIdleTabs }: BrowserTabLimits,
  ) {
    yield* this.#writes.withPermit(
      Effect.uninterruptible(
        writePreferenceFile(this.#path, { version: 1, tabsPerAgent, closeIdleTabs }).pipe(
          Effect.tap(() =>
            Effect.sync(() => {
              this.#limits = { tabsPerAgent, closeIdleTabs };
            }),
          ),
        ),
      ),
    );
    return this.get();
  });
}

function savedLimits(value: unknown): BrowserTabLimits | null {
  if (!isDynamicRecord(value) || value.version !== 1) return null;
  try {
    return decodeBrowserTabLimits(value);
  } catch {
    return null;
  }
}
