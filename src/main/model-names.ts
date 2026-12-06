import { INPUT_LIMITS } from "@codebot/contracts/input-limits";
import {
  customModelName,
  MODEL_VISIBILITY_LIMIT,
  type ProviderModelNameChange,
  type ProviderModelVisibility,
} from "@codebot/contracts/ipc";
import { isDynamicRecord, isString } from "@codebot/contracts/runtime-values";
import { Effect, Result, Semaphore } from "effect";
import { isMissingFileError } from "../backend/file-errors";
import { type PreferenceFileFailure, readPreferenceFile, writePreferenceFile } from "./preference-file";

type ProviderNames = ReadonlyMap<string, string>;

export interface ModelNamesOptions {
  path: string;
  modelsChanged(): void;
}

export class ModelNames {
  readonly #options: ModelNamesOptions;
  #names = new Map<string, ProviderNames>();
  #writes = Semaphore.makeUnsafe(1);

  constructor(options: ModelNamesOptions) {
    this.#options = options;
  }

  load(): Effect.Effect<void, PreferenceFileFailure> {
    return Effect.gen({ self: this }, function* () {
      const loaded = yield* Effect.result(readPreferenceFile(this.#options.path, decodeNames));
      if (Result.isSuccess(loaded)) {
        if (loaded.success) this.#names = loaded.success;
      } else if (!isMissingFileError(loaded.failure.cause) && !(loaded.failure.cause instanceof SyntaxError))
        return yield* loaded.failure;
    });
  }

  nameOf(provider: string, id: string): string | undefined {
    return this.#names.get(provider)?.get(id);
  }

  named<Model extends { provider: string; id: string; name: string }>(models: readonly Model[]): Model[] {
    if (this.#names.size === 0) return [...models];
    const renamed = new Map<string, { from: string; to: string }>();
    for (const model of models) {
      const custom = this.nameOf(model.provider, model.id);
      if (custom !== undefined)
        renamed.set(modelKey(model.provider, model.id), {
          from: model.name,
          to: withServicePrefix(model.provider, model.name, custom),
        });
    }
    if (renamed.size === 0) return [...models];
    return models.map((model) => {
      const own = renamed.get(modelKey(model.provider, model.id));
      if (own) return { ...model, name: own.to };
      const variant = OPENCODE_VARIANT.exec(model.id);
      const base = variant?.[1] === undefined ? undefined : renamed.get(modelKey(model.provider, variant[1]));
      const effort = variant?.[2];
      if (model.provider !== "opencode" || !base || effort === undefined || model.name !== `${base.from} (${effort})`)
        return model;
      return { ...model, name: `${base.to} (${effort})` };
    });
  }

  annotate(visibility: ProviderModelVisibility): ProviderModelVisibility {
    const names = this.#names.get(visibility.provider);
    if (!names) return visibility;
    return {
      ...visibility,
      models: visibility.models.map((model) => {
        const customName = names.get(model.id);
        return customName === undefined ? model : { ...model, customName };
      }),
    };
  }

  rename(change: ProviderModelNameChange): Effect.Effect<void, PreferenceFileFailure> {
    return this.#rename(change);
  }

  readonly #rename = Effect.fn("ModelNames.rename")(function* (this: ModelNames, change: ProviderModelNameChange) {
    yield* this.#writes.withPermit(
      Effect.uninterruptible(
        Effect.suspend(() => {
          const next = withName(this.#names, change);
          if (next === null) return Effect.void;
          return writePreferenceFile(this.#options.path, encodeNames(next)).pipe(
            Effect.tap(() =>
              Effect.sync(() => {
                this.#names = next;
              }),
            ),
          );
        }),
      ),
    );
    this.#options.modelsChanged();
  });
}

const OPENCODE_VARIANT = /^(.*)\/(none|minimal|low|medium|high|xhigh|max|ultra)$/u;

function modelKey(provider: string, id: string): string {
  return `${provider}\u0000${id}`;
}

function withServicePrefix(provider: string, original: string, custom: string): string {
  const separator =
    provider === "opencode" || provider === "acp"
      ? "/"
      : provider === "openrouter"
        ? ": "
        : provider === "hermes"
          ? " \u00b7 "
          : null;
  const end = separator === null ? -1 : original.indexOf(separator);
  if (separator === null || end <= 0) return custom;
  const rest = original.slice(end + separator.length);
  const space = rest.length - rest.trimStart().length;
  const prefixed = `${original.slice(0, end + separator.length + space)}${custom}`;
  return prefixed.length <= INPUT_LIMITS.modelName ? prefixed : custom;
}

function withName(
  current: ReadonlyMap<string, ProviderNames>,
  change: ProviderModelNameChange,
): Map<string, ProviderNames> | null {
  const names = new Map(current.get(change.provider));
  const name = change.name === null ? null : customModelName(change.name);
  if (names.get(change.id) === (name ?? undefined)) return null;
  if (name === null) names.delete(change.id);
  else {
    if (!names.has(change.id) && names.size >= MODEL_VISIBILITY_LIMIT) throw new Error("Too many model names.");
    names.set(change.id, name);
  }
  const next = new Map(current);
  if (names.size > 0) next.set(change.provider, names);
  else next.delete(change.provider);
  return next;
}

function decodeNames(parsed: unknown): Map<string, ProviderNames> | null {
  if (!isDynamicRecord(parsed) || parsed.version !== 1 || !isDynamicRecord(parsed.providers)) return null;
  const decoded = new Map<string, ProviderNames>();
  for (const [provider, entry] of Object.entries(parsed.providers)) {
    if (!isDynamicRecord(entry) || !isDynamicRecord(entry.names)) continue;
    const names = new Map<string, string>();
    for (const [id, value] of Object.entries(entry.names)) {
      const name = isString(value) ? customModelName(value) : null;
      if (name !== null) names.set(id, name);
    }
    if (names.size > 0) decoded.set(provider, names);
  }
  return decoded;
}

function encodeNames(names: ReadonlyMap<string, ProviderNames>) {
  return {
    version: 1,
    providers: Object.fromEntries(
      [...names].map(([provider, entries]) => [provider, { names: Object.fromEntries(entries) }]),
    ),
  };
}
