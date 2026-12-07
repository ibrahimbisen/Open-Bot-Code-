import {
  DEFAULT_LEFTOVER_SETTINGS,
  isLeftoverJob,
  isLeftoverSettings,
  isLeftoverStartedJob,
  LEFTOVER_LIMITS,
  type LeftoverJob,
  type LeftoverSettings,
  type LeftoverStartedJob,
} from "@codebot/contracts/ipc";
import { isDynamicRecord, isNumber } from "@codebot/contracts/runtime-values";
import { Effect, Result, Semaphore } from "effect";
import { isMissingFileError } from "../../backend/file-errors";
import { type PreferenceFileFailure, readPreferenceFile, writePreferenceFile } from "../preference-file";

export interface LeftoverPersonRecord {
  settings: LeftoverSettings;
  jobs: LeftoverJob[];
  started: LeftoverStartedJob[];
  reminded: Record<string, number>;
}

export const EMPTY_LEFTOVER_RECORD: LeftoverPersonRecord = {
  settings: DEFAULT_LEFTOVER_SETTINGS,
  jobs: [],
  started: [],
  reminded: {},
};

type LeftoverRecords = Readonly<Record<string, LeftoverPersonRecord>>;

export class LeftoverStore {
  readonly #path: string;
  #people: LeftoverRecords = {};
  readonly #writes = Semaphore.makeUnsafe(1);

  constructor(path: string) {
    this.#path = path;
  }

  load(): Effect.Effect<void, PreferenceFileFailure> {
    return Effect.gen({ self: this }, function* () {
      const loaded = yield* Effect.result(readPreferenceFile(this.#path, decodeFile));
      if (Result.isSuccess(loaded)) this.#people = loaded.success;
      else if (!isMissingFileError(loaded.failure.cause) && !(loaded.failure.cause instanceof SyntaxError))
        return yield* loaded.failure;
    });
  }

  get(key: string): LeftoverPersonRecord {
    return this.#people[key] ?? EMPTY_LEFTOVER_RECORD;
  }

  keys(): string[] {
    return Object.keys(this.#people);
  }

  update<A>(
    key: string,
    change: (record: LeftoverPersonRecord) => { record: LeftoverPersonRecord; result: A },
  ): Effect.Effect<A, PreferenceFileFailure> {
    return this.#writes.withPermit(
      Effect.uninterruptible(
        Effect.suspend(() => {
          const { record, result } = change(this.get(key));
          const people = { ...this.#people, [key]: trimmed(record) };
          return writePreferenceFile(this.#path, { version: 1, people }).pipe(
            Effect.tap(() =>
              Effect.sync(() => {
                this.#people = people;
              }),
            ),
            Effect.as(result),
          );
        }),
      ),
    );
  }

  remove(key: string): Effect.Effect<void, PreferenceFileFailure> {
    return this.#writes.withPermit(
      Effect.suspend(() => {
        if (!this.#people[key]) return Effect.void;
        const { [key]: _removed, ...people } = this.#people;
        return writePreferenceFile(this.#path, { version: 1, people }).pipe(
          Effect.tap(() =>
            Effect.sync(() => {
              this.#people = people;
            }),
          ),
        );
      }),
    );
  }
}

function trimmed(record: LeftoverPersonRecord): LeftoverPersonRecord {
  return {
    settings: record.settings,
    jobs: record.jobs.slice(0, LEFTOVER_LIMITS.jobs),
    started: record.started.slice(0, LEFTOVER_LIMITS.recent),
    reminded: Object.fromEntries(Object.entries(record.reminded).slice(-LEFTOVER_LIMITS.accounts)),
  };
}

function decodeRecord(value: unknown): LeftoverPersonRecord | null {
  if (!isDynamicRecord(value)) return null;
  const reminded = isDynamicRecord(value.reminded)
    ? Object.fromEntries(
        Object.entries(value.reminded).filter((entry): entry is [string, number] => isNumber(entry[1])),
      )
    : {};
  return {
    settings: isLeftoverSettings(value.settings) ? value.settings : DEFAULT_LEFTOVER_SETTINGS,
    jobs: Array.isArray(value.jobs) ? value.jobs.filter(isLeftoverJob) : [],
    started: Array.isArray(value.started) ? value.started.filter(isLeftoverStartedJob) : [],
    reminded,
  };
}

function decodeFile(value: unknown): LeftoverRecords {
  if (!isDynamicRecord(value) || value.version !== 1 || !isDynamicRecord(value.people)) return {};
  return Object.fromEntries(
    Object.entries(value.people).flatMap(([key, record]) => {
      const decoded = decodeRecord(record);
      return decoded ? [[key, decoded]] : [];
    }),
  );
}
