import {
  isOpenCodeServerMode,
  OPENCODE_SERVER_DEFAULT_USERNAME,
  OPENCODE_SERVER_LIMITS,
  type OpenCodeServerCheck,
  type OpenCodeServerCheckInput,
  type OpenCodeServerMode,
  type OpenCodeServerSettings,
  type OpenCodeServerUpdate,
  openCodeServerUrl,
} from "@codebot/contracts/ipc";
import { isDynamicRecord, isString } from "@codebot/contracts/runtime-values";
import { sourceText } from "@codebot/i18n/source";
import { Effect, Schema, Semaphore } from "effect";
import { checkOpenCodeServer, type OpenCodeServerConnection } from "../backend/opencode-remote-server";
import { PreferenceStore } from "./preference-file";
import type { CodeBotSecretName, ProviderCredentialStore } from "./provider-credential-store";

const OPENCODE_SERVER_PASSWORD_SECRET: CodeBotSecretName = "codebot:opencode-server-password";

interface StoredOpenCodeServer {
  mode: OpenCodeServerMode;
  url: string;
  username: string;
  folder: string;
}

const DEFAULT_SERVER: StoredOpenCodeServer = { mode: "local", url: "", username: "", folder: "" };

export type OpenCodeServerPreferenceStore = PreferenceStore<StoredOpenCodeServer>;

export function createOpenCodeServerPreferenceStore(path: string): OpenCodeServerPreferenceStore {
  return new PreferenceStore<StoredOpenCodeServer>({
    path,
    defaultValue: DEFAULT_SERVER,
    decode: (parsed) => {
      if (!isDynamicRecord(parsed) || parsed.version !== 1 || !isOpenCodeServerMode(parsed.mode)) return null;
      return {
        mode: parsed.mode,
        url: isString(parsed.url) ? parsed.url : "",
        username: isString(parsed.username) ? parsed.username : "",
        folder: isString(parsed.folder) ? parsed.folder : "",
      };
    },
  });
}

class OpenCodeServerRefused extends Error {
  constructor(message: string) {
    super(message);
    this.name = "OpenCodeServerRefused";
  }
}

class OpenCodeServerChangeFailed extends Schema.TaggedError<OpenCodeServerChangeFailed>()(
  "OpenCodeServerChangeFailed",
  { cause: Schema.Defect() },
) {}

export type OpenCodeServerControl = ReturnType<typeof openCodeServerControl>;

function checkedUpdate(update: OpenCodeServerUpdate): StoredOpenCodeServer {
  const username = update.username.trim();
  const folder = update.folder.trim();
  if (username.length > OPENCODE_SERVER_LIMITS.username || folder.length > OPENCODE_SERVER_LIMITS.folder)
    throw new OpenCodeServerRefused(sourceText("error.provider.opencodeRemoteFieldTooLong"));
  if (update.password !== null && update.password.length > OPENCODE_SERVER_LIMITS.password)
    throw new OpenCodeServerRefused(sourceText("error.provider.opencodeRemoteFieldTooLong"));
  const url = update.url.trim() === "" ? "" : openCodeServerUrl(update.url);
  if (url === null) throw new OpenCodeServerRefused(sourceText("error.provider.opencodeRemoteInvalidUrl"));
  if (update.mode === "remote" && url === "")
    throw new OpenCodeServerRefused(sourceText("error.provider.opencodeRemoteNoAddress"));
  return { mode: update.mode, url, username, folder };
}

export function openCodeServerControl(
  store: OpenCodeServerPreferenceStore,
  credentials: Pick<ProviderCredentialStore, "secret" | "setSecrets">,
  changed: () => Effect.Effect<void>,
  check: typeof checkOpenCodeServer = checkOpenCodeServer,
) {
  const changes = Semaphore.makeUnsafe(1);
  const fail = (cause: unknown) => new OpenCodeServerChangeFailed({ cause });
  const password = () => credentials.secret(OPENCODE_SERVER_PASSWORD_SECRET);

  const get = (): OpenCodeServerSettings => {
    const stored = store.get();
    return { ...stored, passwordSaved: password() !== null };
  };

  const resolve = (): OpenCodeServerConnection | null => {
    const stored = store.get();
    if (stored.mode !== "remote" || !stored.url) return null;
    return {
      url: stored.url,
      username: stored.username || OPENCODE_SERVER_DEFAULT_USERNAME,
      password: password(),
      folder: stored.folder || null,
    };
  };

  return {
    get,
    resolve,
    check: (input: OpenCodeServerCheckInput): Promise<OpenCodeServerCheck> =>
      check({
        url: input.url,
        username: input.username.trim() || OPENCODE_SERVER_DEFAULT_USERNAME,
        password: input.password ?? password(),
      }),
    set: Effect.fn("OpenCodeServer.set")(function* (update: OpenCodeServerUpdate) {
      return yield* changes.withPermit(
        Effect.gen(function* () {
          const before = JSON.stringify(resolve());
          const next = yield* Effect.try({ try: () => checkedUpdate(update), catch: fail });
          const secret = update.clearPassword ? null : update.password;
          if (update.clearPassword || (secret !== null && secret !== ""))
            yield* credentials
              .setSecrets([[OPENCODE_SERVER_PASSWORD_SECRET, secret || null]])
              .pipe(Effect.mapError((error) => fail(error.cause)));
          yield* store.set(next).pipe(Effect.mapError(fail));
          if (JSON.stringify(resolve()) !== before) yield* changed();
          return get();
        }),
      );
    }),
  };
}
