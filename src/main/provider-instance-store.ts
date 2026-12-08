import { statSync } from "node:fs";
import { isAbsolute } from "node:path";
import {
  agentProviderName,
  claudeLaunchFlags,
  isProviderAccountId,
  isProviderInstanceProvider,
  PROVIDER_ENVIRONMENT_LIMITS,
  PROVIDER_ENVIRONMENT_NAME_PATTERN,
  PROVIDER_INSTANCE_LIMITS,
  type ProviderInstanceProblem,
  type ProviderInstanceProvider,
  type ProviderInstanceRef,
  type ProviderInstanceSetup,
  type ProviderInstanceUpdate,
  providerInstanceTakesArguments,
  providerInstanceVariableProblem,
} from "@codebot/contracts/ipc";
import { isDynamicRecord, isString } from "@codebot/contracts/runtime-values";
import { sourceText } from "@codebot/i18n/source";
import { Effect, Schema, Semaphore } from "effect";
import type { ProviderInstanceLaunch } from "../backend/provider-drivers";
import { PreferenceStore } from "./preference-file";
import {
  type CodeBotSecretName,
  CredentialFileTooLarge,
  type CredentialStoreFailure,
  type ProviderCredentialStore,
} from "./provider-credential-store";

interface StoredVariable {
  name: string;
  sensitive: boolean;
  value?: string;
}

interface StoredInstance {
  variables: StoredVariable[];
  cliPath: string | null;
  launchArguments: string[];
}

interface StoredInstances {
  instances: Record<string, StoredInstance>;
}

function instanceKey(provider: ProviderInstanceProvider, accountId: string): string {
  return `${provider}:${accountId}`;
}

export function providerInstanceSecret(
  provider: ProviderInstanceProvider,
  accountId: string,
  name: string,
): CodeBotSecretName {
  return `codebot:provider-env:${provider}@${accountId}:${name}`;
}

function decodeVariable(value: unknown): StoredVariable | null {
  if (!isDynamicRecord(value) || !isString(value.name) || typeof value.sensitive !== "boolean") return null;
  if (!PROVIDER_ENVIRONMENT_NAME_PATTERN.test(value.name)) return null;
  if (value.sensitive) return { name: value.name, sensitive: true };
  return isString(value.value) ? { name: value.name, sensitive: false, value: value.value } : null;
}

function decodeInstance(value: unknown): StoredInstance | null {
  if (!isDynamicRecord(value) || !Array.isArray(value.variables) || !Array.isArray(value.launchArguments)) return null;
  if (!(value.cliPath === null || isString(value.cliPath))) return null;
  return {
    variables: value.variables.flatMap((item) => {
      const variable = decodeVariable(item);
      return variable ? [variable] : [];
    }),
    cliPath: value.cliPath,
    launchArguments: value.launchArguments.filter(isString),
  };
}

function validKey(key: string): boolean {
  const [provider, accountId, ...rest] = key.split(":");
  return rest.length === 0 && isProviderInstanceProvider(provider) && isProviderAccountId(accountId);
}

export type ProviderInstancePreferenceStore = PreferenceStore<StoredInstances>;

export function createProviderInstancePreferenceStore(path: string): ProviderInstancePreferenceStore {
  return new PreferenceStore<StoredInstances>({
    path,
    defaultValue: { instances: {} },
    decode: (parsed) => {
      if (!isDynamicRecord(parsed) || parsed.version !== 1 || !isDynamicRecord(parsed.instances)) return null;
      const instances: Record<string, StoredInstance> = {};
      for (const [key, value] of Object.entries(parsed.instances)) {
        const instance = validKey(key) ? decodeInstance(value) : null;
        if (instance) instances[key] = instance;
      }
      return { instances };
    },
  });
}

export class ProviderInstanceRefused extends Error {
  constructor(message: string) {
    super(message);
    this.name = "ProviderInstanceRefused";
  }
}

class ProviderInstanceChangeFailed extends Schema.TaggedError<ProviderInstanceChangeFailed>()(
  "ProviderInstanceChangeFailed",
  { cause: Schema.Defect() },
) {}

const PROBLEM_TEXT = {
  name: "error.provider.environmentNameInvalid",
  reserved: "error.provider.environmentNameReserved",
  duplicate: "error.provider.environmentNameDuplicate",
} as const satisfies Record<ProviderInstanceProblem, string>;

export interface ProviderInstanceAccounts {
  exists(provider: ProviderInstanceProvider, accountId: string): boolean;
  add(provider: ProviderInstanceProvider, label: string | null): Effect.Effect<string, { readonly cause: unknown }>;
  changed(provider: ProviderInstanceProvider, accountId: string): Effect.Effect<void>;
}

export type ProviderInstanceControl = ReturnType<typeof providerInstanceControl>;

export function providerInstanceControl(
  store: ProviderInstancePreferenceStore,
  credentials: Pick<ProviderCredentialStore, "secret" | "setSecrets">,
  accounts: () => ProviderInstanceAccounts,
) {
  const changes = Semaphore.makeUnsafe(1);
  const revisions = new Map<string, number>();
  const fail = (cause: unknown) => new ProviderInstanceChangeFailed({ cause });
  const failSecrets = (error: CredentialStoreFailure) =>
    fail(
      error.cause instanceof CredentialFileTooLarge
        ? new ProviderInstanceRefused(sourceText("error.provider.environmentSecretsTooLarge"))
        : error.cause,
    );
  const stored = (provider: ProviderInstanceProvider, accountId: string) =>
    store.get().instances[instanceKey(provider, accountId)];
  const secret = (provider: ProviderInstanceProvider, accountId: string, name: string) =>
    credentials.secret(providerInstanceSecret(provider, accountId, name));
  const requireAccount = (provider: ProviderInstanceProvider, accountId: string) => {
    if (!accounts().exists(provider, accountId))
      throw new ProviderInstanceRefused(
        sourceText("error.provider.accountNotFound", { provider: agentProviderName(provider) }),
      );
  };

  const setup = (provider: ProviderInstanceProvider, accountId: string): ProviderInstanceSetup => {
    const instance = stored(provider, accountId);
    return {
      provider,
      accountId,
      variables: (instance?.variables ?? []).map((variable) =>
        variable.sensitive
          ? {
              name: variable.name,
              value: "",
              sensitive: true,
              stored: secret(provider, accountId, variable.name) !== null,
            }
          : { name: variable.name, value: variable.value ?? "", sensitive: false, stored: false },
      ),
      cliPath: instance?.cliPath ?? null,
      launchArguments: [...(instance?.launchArguments ?? [])],
    };
  };

  const resolve = (provider: string, accountId: string): ProviderInstanceLaunch | null => {
    if (!isProviderInstanceProvider(provider)) return null;
    const instance = stored(provider, accountId);
    if (!instance) return null;
    const variables: Record<string, string> = {};
    for (const variable of instance.variables) {
      const value = variable.sensitive ? secret(provider, accountId, variable.name) : (variable.value ?? "");
      if (value !== null) variables[variable.name] = value;
    }
    return {
      variables,
      cliPath: instance.cliPath,
      launchArguments: providerInstanceTakesArguments(provider) ? instance.launchArguments : [],
      revision: String(revisions.get(instanceKey(provider, accountId)) ?? 0),
    };
  };

  const write = (provider: ProviderInstanceProvider, accountId: string, instance: StoredInstance | null) =>
    store.update(({ instances }) => {
      const { [instanceKey(provider, accountId)]: _previous, ...rest } = instances;
      return { instances: instance ? { ...rest, [instanceKey(provider, accountId)]: instance } : rest };
    });

  return {
    get: (ref: ProviderInstanceRef): ProviderInstanceSetup => {
      requireAccount(ref.provider, ref.accountId);
      return setup(ref.provider, ref.accountId);
    },
    resolve,
    set: Effect.fn("ProviderInstances.set")(function* (update: ProviderInstanceUpdate) {
      return yield* changes.withPermit(
        Effect.gen(function* () {
          const { provider } = update;
          const previous = update.accountId ? (stored(provider, update.accountId)?.variables ?? []) : [];
          const next = yield* Effect.try({
            try: () => {
              if (update.accountId) requireAccount(provider, update.accountId);
              return checked(update, previous, (name) =>
                update.accountId ? secret(provider, update.accountId, name) : null,
              );
            },
            catch: fail,
          });
          const accountId =
            update.accountId ??
            (yield* accounts()
              .add(provider, update.label ?? null)
              .pipe(Effect.mapError(fail)));
          const written = next.variables.flatMap((variable) =>
            variable.sensitive && variable.value !== null
              ? [[providerInstanceSecret(provider, accountId, variable.name), variable.value] as const]
              : [],
          );
          if (written.length > 0) yield* credentials.setSecrets(written).pipe(Effect.mapError(failSecrets));
          const instance: StoredInstance = {
            variables: next.variables.map((variable) =>
              variable.sensitive
                ? { name: variable.name, sensitive: true }
                : { name: variable.name, sensitive: false, value: variable.value ?? "" },
            ),
            cliPath: next.cliPath,
            launchArguments: next.launchArguments,
          };
          const empty =
            instance.variables.length === 0 && instance.cliPath === null && instance.launchArguments.length === 0;
          yield* write(provider, accountId, empty ? null : instance).pipe(Effect.mapError(fail));
          const keep = new Set(
            next.variables.filter((variable) => variable.sensitive).map((variable) => variable.name),
          );
          const removed = previous.flatMap((variable) =>
            variable.sensitive && !keep.has(variable.name)
              ? [[providerInstanceSecret(provider, accountId, variable.name), null] as const]
              : [],
          );
          if (removed.length > 0) yield* credentials.setSecrets(removed).pipe(Effect.mapError(failSecrets));
          const key = instanceKey(provider, accountId);
          revisions.set(key, (revisions.get(key) ?? 0) + 1);
          yield* accounts().changed(provider, accountId);
          return setup(provider, accountId);
        }),
      );
    }),
    remove: (provider: string, accountId: string): Effect.Effect<void> => {
      if (!isProviderInstanceProvider(provider)) return Effect.void;
      const instance = stored(provider, accountId);
      if (!instance) return Effect.void;
      const secrets = instance.variables.flatMap((variable) =>
        variable.sensitive ? [[providerInstanceSecret(provider, accountId, variable.name), null] as const] : [],
      );
      return changes
        .withPermit(
          Effect.gen(function* () {
            yield* write(provider, accountId, null);
            if (secrets.length > 0) yield* credentials.setSecrets(secrets);
            revisions.delete(instanceKey(provider, accountId));
          }),
        )
        .pipe(Effect.ignore);
    },
  };
}

function checkedCliPath(path: string | null): string | null {
  const trimmed = path?.trim() ?? "";
  if (trimmed.length === 0) return null;
  let file = false;
  try {
    file = isAbsolute(trimmed) && statSync(trimmed).isFile();
  } catch {
    file = false;
  }
  if (!file) throw new ProviderInstanceRefused(sourceText("error.provider.instanceCliPathInvalid", { path: trimmed }));
  return trimmed;
}

function checkedArguments(provider: ProviderInstanceProvider, launchArguments: readonly string[]): string[] {
  const list = launchArguments.map((argument) => argument.trim()).filter((argument) => argument.length > 0);
  if (list.length === 0) return [];
  if (!providerInstanceTakesArguments(provider))
    throw new ProviderInstanceRefused(
      sourceText("error.provider.instanceArgumentsUnsupported", { provider: agentProviderName(provider) }),
    );
  if (list.length > PROVIDER_INSTANCE_LIMITS.launchArguments)
    throw new ProviderInstanceRefused(
      sourceText("error.provider.instanceArgumentsTooMany", { limit: PROVIDER_INSTANCE_LIMITS.launchArguments }),
    );
  if (
    list.some((argument) => argument.length > PROVIDER_INSTANCE_LIMITS.launchArgument || /[\0\r\n]/.test(argument)) ||
    (provider === "claude" && claudeLaunchFlags(list) === null)
  )
    throw new ProviderInstanceRefused(sourceText("error.provider.instanceArgumentsInvalid"));
  return list;
}

function checked(
  update: ProviderInstanceUpdate,
  previous: readonly StoredVariable[],
  secret: (name: string) => string | null,
): {
  variables: { name: string; sensitive: boolean; value: string | null }[];
  cliPath: string | null;
  launchArguments: string[];
} {
  if (update.variables.length > PROVIDER_ENVIRONMENT_LIMITS.variables)
    throw new ProviderInstanceRefused(
      sourceText("error.provider.environmentTooMany", { limit: PROVIDER_ENVIRONMENT_LIMITS.variables }),
    );
  const names = update.variables.map((variable) => variable.name.trim());
  const variables = update.variables.map((variable, index) => {
    const name = names[index] ?? "";
    const problem = providerInstanceVariableProblem(update.provider, name, names);
    if (problem) throw new ProviderInstanceRefused(sourceText(PROBLEM_TEXT[problem], { name }));
    if (variable.value !== null && variable.value.length > PROVIDER_ENVIRONMENT_LIMITS.value)
      throw new ProviderInstanceRefused(sourceText("error.provider.environmentValueTooLong", { name }));
    if (variable.value === null) {
      const kept =
        variable.sensitive && previous.some((item) => item.name === name && item.sensitive) && secret(name) !== null;
      if (!kept) throw new ProviderInstanceRefused(sourceText("error.provider.customAgentEnvValueMissing", { name }));
    }
    return { name, sensitive: variable.sensitive, value: variable.value };
  });
  return {
    variables,
    cliPath: checkedCliPath(update.cliPath),
    launchArguments: checkedArguments(update.provider, update.launchArguments),
  };
}
