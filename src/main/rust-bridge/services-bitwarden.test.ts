// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: files are read back as untyped JSON; the compared outcome is the check.
// biome-ignore-all lint/plugin: the twins compare untyped outcomes, files and log lines; the equal views are the check.
// The Bitwarden connector service in TypeScript and in Rust (services-probe, `services:bw.host.*`), side by side.
//   - A fake `bw` CLI (a POSIX shell script) answers from vault files next to it and logs each run: its arguments,
//     the secrets in its environment and the names of all its variables. Each twin finds its own copy on PATH, so no
//     real `bw` and no login shell ever runs.
//   - Each step runs on both twins: the TypeScript service, and the same service with `host.rust` (it then runs in
//     Rust). The results, errors, statuses, status events, log lines, CLI runs, record files and CLI data must be the
//     same.
//   - The record file is sealed with the fake safeStorage (test password); Rust gets the same test keys, so each
//     twin also reads the file of the other.
//   - One case runs the Rust twin in the real codebot-core sidecar (the app's connection) with the app's key file.
// Build the probe: `cargo build -p codebot-services --bin services-probe` (CARGO_TARGET_DIR or
// CODEBOT_SERVICES_PROBE_BIN), and the core: `cargo build -p codebot-core` (CARGO_TARGET_DIR).
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { BitwardenConnectorStatus } from "@codebot/contracts/ipc";
import { teeLogLines } from "@codebot/logging";
import { Effect, Result } from "effect";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { BitwardenConnectorService } from "../bitwarden-connector-service";
import { BitwardenConnectorStore } from "../bitwarden-connector-store";
import { createSecretStorage, SECRET_STORAGE_KEY_FILE, type SecretStorageCipher } from "../secret-storage-cipher";
import { type RequestOptions, RustBridgeClient, type RustBridgeStatus, type RustEventListener } from "./client";
import type { ServicesEventRpc, ServicesSource } from "./services";
import { fakeElectron } from "./test-support/fake-safe-storage";
import { ServicesProbe, servicesProbeBinary } from "./test-support/services-probe";

// The secret storage gets its Electron parts from each twin (`electron` option); nothing else may reach Electron.
vi.mock("electron", () => ({ app: {}, safeStorage: {} }));

const PASSWORD = "bitwarden host test password";
const SESSION = "fake-session-key-0001";
const FOLDER = "f0000000-0000-0000-0000-00000000c0de";
const ITEM = "a0000000-0000-0000-0000-000000000001";
const OUTSIDE = "a0000000-0000-0000-0000-000000000002";
const EXACT = "a0000000-0000-0000-0000-000000000007";
const SERVER = "https://vault.example.test";
const ORIGIN = "https://example.test";
const API_KEY = { clientId: "user.fake-client", clientSecret: "fake-client-secret", masterPassword: "fake master ✓" };
const STORE_FILE = "bitwarden-connector.json";
const DATA = "bitwarden-host";
const DISCONNECTED: BitwardenConnectorStatus = { connected: false, connecting: false, serverUrl: null, error: null };
const SLOW_TEST_MS = 120_000;

/** The fake CLI. Switch files in `vault/` make a command wait (`sleep-<command>`) or fail (`fail-<command>`). */
const FAKE_BW = `#!/bin/sh
here=$(dirname "$0")
names=$(env | sed 's/=.*//' | LC_ALL=C sort | tr '\\n' ',')
printf '%s|S=%s|I=%s|C=%s|P=%s|D=%s|N=%s|E=%s\\n' "$*" "\${BW_SESSION-}" "\${BW_CLIENTID-}" "\${BW_CLIENTSECRET-}" "\${BW_PASSWORD-}" "\${BITWARDENCLI_APPDATA_DIR-}" "\${BITWARDENCLI_INTERACTIVE-}" "$names" >> "$here/log"
key="$1"
case "$2" in ""|-*) ;; *) key="$1-$2" ;; esac
vault="$here/vault"
if [ -f "$vault/sleep-$key" ]; then sleep "$(cat "$vault/sleep-$key")"; fi
if [ -f "$vault/fail-$key" ]; then echo "fake failure" >&2; exit 1; fi
state="\${BITWARDENCLI_APPDATA_DIR:-$here/home}"
case "$key" in
  status)
    if [ -f "$state/login" ]; then s=locked; else s=unauthenticated; fi
    if [ -f "$state/server" ]; then printf '{"serverUrl":"%s","status":"%s"}' "$(cat "$state/server")" "$s"
    else printf '{"serverUrl":null,"status":"%s"}' "$s"; fi
    exit 0 ;;
  config-server) mkdir -p "$state"; printf '%s' "$3" > "$state/server"; exit 0 ;;
  logout) rm -f "$state/login"; exit 0 ;;
  login)
    if [ "$BW_CLIENTID" = "$(cat "$vault/client-id")" ] && [ "$BW_CLIENTSECRET" = "$(cat "$vault/client-secret")" ]; then
      mkdir -p "$state"; : > "$state/login"; exit 0
    fi
    echo "Invalid API key." >&2; exit 1 ;;
  unlock)
    [ -f "$state/login" ] || { echo "You are not logged in." >&2; exit 1; }
    if [ -f "$vault/backfill-once" ]; then rm -f "$vault/backfill-once"; echo "KeyIdBackfillError: no user key id" >&2; exit 1; fi
    if [ "$BW_PASSWORD" = "$(cat "$vault/master")" ]; then cat "$vault/session"; echo; exit 0; fi
    echo "Invalid master password." >&2; exit 1 ;;
esac
[ "$BW_SESSION" = "$(cat "$vault/session")" ] || { echo "Vault is locked." >&2; exit 1; }
case "$key" in
  sync) echo "Syncing complete." ;;
  list-folders) cat "$vault/folders.json" ;;
  list-items) cat "$vault/items.json" ;;
  get-item) cat "$vault/item-$3.json" 2>/dev/null || { echo "Not found." >&2; exit 1; } ;;
  get-totp) cat "$vault/totp-$3.txt" 2>/dev/null || { echo "Not found." >&2; exit 1; } ;;
  *) echo "Unknown command." >&2; exit 1 ;;
esac
`;

const login = (id: string, folderId: string | null, extra: Record<string, unknown> = {}) => ({
  id,
  name: `Login ${id.slice(-1)}`,
  type: 1,
  folderId,
  login: {
    username: "ada",
    password: `pw-${id.slice(-1)}`,
    totp: "otpauth://totp/fake",
    uris: [{ uri: `${ORIGIN}/sign-in`, match: null }],
  },
  ...extra,
});

const ITEMS = [
  login(ITEM, FOLDER),
  login(OUTSIDE, null),
  login("a0000000-0000-0000-0000-000000000003", FOLDER, { reprompt: 1 }),
  { id: "a0000000-0000-0000-0000-000000000004", name: "Note", type: 2, folderId: FOLDER },
  login("a0000000-0000-0000-0000-000000000005", FOLDER, { deletedDate: "2026-01-01T00:00:00.000Z" }),
  login("a0000000-0000-0000-0000-000000000006", FOLDER, { type: 1.5 }),
  {
    ...login(EXACT, FOLDER),
    login: { username: null, uris: [{ uri: `${ORIGIN}/exact`, match: 1 }, { uri: "http://example.test" }] },
  },
];

const SHARED = [
  { id: null, name: "No Folder" },
  { id: FOLDER, name: "Shared with CodeBot", object: "folder" },
];

/** Writes the vault of one fake CLI (and clears its log and switches). */
function writeVault(bin: string) {
  const vault = join(bin, "vault");
  rmSync(vault, { recursive: true, force: true });
  rmSync(join(bin, "log"), { force: true });
  mkdirSync(vault, { recursive: true });
  const put = (name: string, text: string) => writeFileSync(join(vault, name), text);
  put("session", SESSION);
  put("client-id", API_KEY.clientId);
  put("client-secret", API_KEY.clientSecret);
  put("master", API_KEY.masterPassword);
  put("folders.json", JSON.stringify(SHARED));
  put("items.json", JSON.stringify(ITEMS));
  for (const item of ITEMS) put(`item-${item.id}.json`, JSON.stringify(item));
  put(`totp-${ITEM}.txt`, "123456\n");
}

function writeCli(bin: string) {
  mkdirSync(bin, { recursive: true });
  writeFileSync(join(bin, "bw"), FAKE_BW);
  chmodSync(join(bin, "bw"), 0o755);
  writeVault(bin);
}

interface Twin {
  name: "typescript" | "rust";
  bin: string;
  userData: string;
  cipher: SecretStorageCipher;
  service: BitwardenConnectorService;
  events: BitwardenConnectorStatus[];
}

const typescriptOnly: ServicesSource = () => Promise.resolve(undefined);

const scratch = (prefix: string) => realpathSync(mkdtempSync(join(tmpdir(), prefix)));

/** `keyAvailable: false`: Electron has no key (no Keychain item), so the app's own key file seals the record. */
function twinService(
  name: Twin["name"],
  bin: string,
  rust: ServicesSource | null,
  userData = scratch("svc-bw-"),
  keyAvailable = true,
): Twin {
  const electron = fakeElectron({ platform: "darwin", password: PASSWORD, userData, keyAvailable });
  const storage = createSecretStorage({
    keyPath: join(userData, SECRET_STORAGE_KEY_FILE),
    platform: "darwin",
    electron,
  });
  const cipher = storage.cipher(() => "Secure storage is not available.");
  const storePath = join(userData, STORE_FILE);
  const dataDirectory = join(userData, DATA);
  const service = new BitwardenConnectorService({
    host: {
      store: new BitwardenConnectorStore(storePath, cipher, typescriptOnly),
      dataDirectory,
      installCli: null,
      ...(rust ? { rust: { source: rust, cipher, host: { storePath, dataDirectory, cliInstall: null } } } : {}),
    },
  });
  const twin: Twin = { name, bin, userData, cipher, service, events: [] };
  service.onChanged((status) => twin.events.push(status));
  return twin;
}

function messageOf(error: unknown): string {
  let current = error;
  for (let depth = 0; current && typeof current === "object" && "cause" in current && depth < 5; depth++)
    current = (current as { cause: unknown }).cause;
  return current instanceof Error ? current.message : String(current);
}

async function settle(effect: Effect.Effect<unknown, unknown>): Promise<unknown> {
  const result = await Effect.runPromise(Effect.result(effect));
  if (Result.isSuccess(result)) return { ok: result.success ?? null };
  const failure = result.failure as { _tag?: string };
  return { tag: failure._tag ?? null, error: messageOf(failure) };
}

/** The CLI runs of a twin since the last look, with its own folders written as placeholders. */
function takeRuns(t: Twin): string[] {
  const path = join(t.bin, "log");
  if (!existsSync(path)) return [];
  const lines = readFileSync(path, "utf8").split("\n").filter(Boolean);
  rmSync(path);
  return lines.map((line) => line.replaceAll(t.userData, "<userData>"));
}

/**
 * The record file opened with the twin's own cipher (the time of the connect differs), the format of its sealed bytes
 * (`v10`: Electron's key, `obk1`: the app's key file), whether the key file is there, and the CLI data.
 */
function filesOf(t: Twin): unknown {
  const path = join(t.userData, STORE_FILE);
  let record: unknown = null;
  if (existsSync(path)) {
    const envelope = JSON.parse(readFileSync(path, "utf8")) as { version: number; record: string };
    const sealed = Buffer.from(envelope.record, "base64");
    const opened = JSON.parse(t.cipher.decrypt(sealed)) as Record<string, unknown>;
    const keyFileFormat = sealed.subarray(0, 4).toString("latin1") === "obk1";
    const format = keyFileFormat ? "obk1" : sealed.subarray(0, 3).toString("latin1");
    record = { version: envelope.version, ...opened, connectedAt: typeof opened.connectedAt, format };
  }
  const data = join(t.userData, DATA);
  return {
    record,
    keyFile: existsSync(join(t.userData, SECRET_STORAGE_KEY_FILE)),
    data: existsSync(data) ? readdirSync(data).sort() : null,
  };
}

/** A log line without its time, and without the stack of its cause (the stacks differ). */
const logLine = (t: Twin, line: string) =>
  line
    .replace(/^\S+ /u, "")
    .replace(/,"stack":.*$/u, ',"stack":<stack>')
    .replaceAll(t.userData, "<userData>");

async function until(what: string, done: () => boolean) {
  const started = Date.now();
  while (!done()) {
    if (Date.now() - started > 30_000) throw new Error(`Timed out: ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** Waits until the fake CLI of `t` logged a run whose arguments start with `command`. */
const ran = (t: Twin, command: string) => {
  const log = join(t.bin, "log");
  return until(`bw ${command}`, () => existsSync(log) && `\n${readFileSync(log, "utf8")}`.includes(`\n${command}`));
};

type Step = (t: Twin) => Effect.Effect<unknown, unknown> | Promise<unknown> | unknown;

/**
 * Runs each step on both twins; after each one everything a person or the app can see must be the same. `scopes`: the
 * loggers whose lines are compared.
 */
async function same(
  label: string,
  pair: [Twin, Twin],
  steps: [string, Step][],
  scopes: readonly string[] = ["bitwarden-connector"],
) {
  for (const [name, step] of steps) {
    const views = [];
    for (const t of pair) {
      t.events.length = 0;
      const logs: string[] = [];
      const stopLogs = teeLogLines([...scopes], (line) => logs.push(logLine(t, line)));
      let outcome: unknown;
      try {
        const value = step(t);
        outcome = Effect.isEffect(value)
          ? await settle(value as Effect.Effect<unknown, unknown>)
          : { ok: (await value) ?? null };
      } catch (error) {
        outcome = { thrown: messageOf(error) };
      } finally {
        stopLogs();
      }
      views.push({
        outcome,
        status: t.service.status(),
        events: [...t.events],
        logs,
        runs: takeRuns(t),
        files: filesOf(t),
      });
    }
    expect(views[1], `${label}: ${name}`).toEqual(views[0]);
  }
}

const connectingEnds = (t: Twin) => until("the connect ends", () => !t.service.status().connecting);

/** `connectWithApiKey`, then the wait for the connect in the background (its events belong to this step). */
const connectWithApiKey = async (t: Twin, input: Partial<typeof API_KEY> & { serverUrl?: string } = {}) => {
  const status = await Effect.runPromise(t.service.connectWithApiKey({ serverUrl: SERVER, ...API_KEY, ...input }));
  await connectingEnds(t);
  return status;
};

const switchOn = (t: Twin, name: string, text = "") => writeFileSync(join(t.bin, "vault", name), text);
const switchOff = (t: Twin, name: string) => rmSync(join(t.bin, "vault", name), { force: true });

describe.skipIf(!servicesProbeBinary || process.platform === "win32")(
  "the Bitwarden host in Rust (services-probe)",
  () => {
    let probe: ServicesProbe | undefined;
    const requests: string[] = [];
    let rust: ServicesSource = typescriptOnly;
    let typescriptBin = "";
    let rustBin = "";
    const path = process.env.PATH;

    beforeAll(() => {
      const binaries = scratch("svc-bw-bin-");
      typescriptBin = join(binaries, "typescript");
      rustBin = join(binaries, "rust");
      writeCli(typescriptBin);
      writeCli(rustBin);
      // Each twin finds its own fake CLI first: TypeScript reads this process's PATH, Rust the probe's.
      process.env.PATH = `${typescriptBin}:/usr/bin:/bin`;
      const started = new ServicesProbe(servicesProbeBinary as string, {
        CODEBOT_SAFE_STORAGE_TEST_PASSWORD: PASSWORD,
        PATH: `${rustBin}:/usr/bin:/bin`,
      });
      probe = started;
      // Every Rust call is noted, so that a case can show that it ran in Rust.
      const noted: ServicesEventRpc = {
        request: <T>(method: string, params?: unknown) => {
          requests.push(method);
          return started.request<T>(method, params);
        },
        onEvent: (listener) => started.onEvent(listener),
      };
      rust = () => Promise.resolve(noted);
    });
    afterAll(() => {
      process.env.PATH = path;
      probe?.stop();
    });

    const pair = (): [Twin, Twin] => {
      writeVault(typescriptBin);
      writeVault(rustBin);
      return [twinService("typescript", typescriptBin, null), twinService("rust", rustBin, rust)];
    };
    const load = (t: Twin) => t.service.load();

    it(
      "reads logins and secrets with a session key",
      async () => {
        const twins = pair();
        requests.length = 0;
        await same("session key", twins, [
          ["load", load],
          ["a wrong key", (t) => t.service.connect("not-the-session")],
          ["connect", (t) => t.service.connect(SESSION)],
          ["logins", (t) => t.service.loginsFor(ORIGIN)],
          ["logins of another site", (t) => t.service.loginsFor("https://other.example.test")],
          ["password", (t) => t.service.secretFor(ITEM, ORIGIN, "password")],
          ["one-time code", (t) => t.service.secretFor(ITEM, ORIGIN, "totp")],
          ["no one-time code", (t) => t.service.secretFor(EXACT, ORIGIN, "totp")],
          ["a login outside the folder", (t) => t.service.secretFor(OUTSIDE, ORIGIN, "password")],
          ["not an item id", (t) => t.service.secretFor("../etc", ORIGIN, "password")],
          [
            "an item that is not there",
            (t) => t.service.secretFor("b0000000-0000-0000-0000-000000000001", ORIGIN, "password"),
          ],
          [
            "a failed read",
            (t) => {
              switchOn(t, "fail-list-items");
              return t.service.loginsFor(ORIGIN);
            },
          ],
          [
            "a read after the failure",
            (t) => {
              switchOff(t, "fail-list-items");
              return t.service.loginsFor(ORIGIN);
            },
          ],
          ["disconnect", (t) => t.service.disconnect()],
          ["no connection", (t) => t.service.loginsFor(ORIGIN)],
          ["no connection for a secret", (t) => t.service.secretFor(ITEM, ORIGIN, "password")],
          ["dispose", (t) => t.service.dispose()],
        ]);
        expect(requests).toContain("services:bw.host.connect");
        expect(requests).toContain("services:bw.host.secretFor");
      },
      SLOW_TEST_MS,
    );

    it(
      "needs exactly one shared folder with an id",
      async () => {
        const twins = pair();
        const folders = (t: Twin, list: unknown) => switchOn(t, "folders.json", JSON.stringify(list));
        await same("folder", twins, [
          ["load", load],
          [
            "two shared folders",
            (t) => {
              folders(t, [...SHARED, { id: "f2", name: "Shared with CodeBot" }]);
              return t.service.connect(SESSION);
            },
          ],
          [
            "a shared folder without an id",
            (t) => {
              folders(t, [{ id: null, name: "Shared with CodeBot" }]);
              return t.service.connect(SESSION);
            },
          ],
          [
            "an empty id",
            (t) => {
              folders(t, [{ id: "", name: "Shared with CodeBot" }]);
              return t.service.connect(SESSION);
            },
          ],
          [
            "not a folder list",
            (t) => {
              folders(t, { folders: [] });
              return t.service.connect(SESSION);
            },
          ],
          [
            "a failed sync",
            (t) => {
              folders(t, SHARED);
              switchOn(t, "fail-sync");
              return t.service.connect(SESSION);
            },
          ],
          ["dispose", (t) => t.service.dispose()],
        ]);
      },
      SLOW_TEST_MS,
    );

    it(
      "connects with an API key in the background, keeps it and unlocks it again after a restart",
      async () => {
        const twins = pair();
        requests.length = 0;
        await same("API key", twins, [
          ["load", load],
          ["not an https server", (t) => connectWithApiKey(t, { serverUrl: "http://vault.example.test" })],
          ["a server with a query", (t) => connectWithApiKey(t, { serverUrl: `${SERVER}/?a=1` })],
          ["no client secret", (t) => connectWithApiKey(t, { clientSecret: "  " })],
          ["connect", (t) => connectWithApiKey(t, { serverUrl: ` ${SERVER}/ `, clientId: ` ${API_KEY.clientId} ` })],
          ["logins", (t) => t.service.loginsFor(ORIGIN)],
          ["dispose", (t) => t.service.dispose()],
        ]);
        expect(requests).toContain("services:bw.host.connectWithApiKey");
        // A restart of the app: new services on the same files.
        const [first, second] = twins;
        const restarted: [Twin, Twin] = [
          twinService(first.name, first.bin, null, first.userData),
          twinService(second.name, second.bin, rust, second.userData),
        ];
        await same("after a restart", restarted, [
          ["load", load],
          ["logins (an unlock with the stored key)", (t) => t.service.loginsFor(ORIGIN)],
          ["password", (t) => t.service.secretFor(ITEM, ORIGIN, "password")],
          [
            "a failed read ends the session",
            (t) => {
              switchOn(t, "fail-get-item");
              return t.service.secretFor(ITEM, ORIGIN, "password");
            },
          ],
          [
            "the next read unlocks again",
            (t) => {
              switchOff(t, "fail-get-item");
              return t.service.secretFor(ITEM, ORIGIN, "totp");
            },
          ],
          [
            "an unlock that fails",
            async (t) => {
              switchOn(t, "fail-get-item");
              const read = await settle(t.service.secretFor(ITEM, ORIGIN, "password"));
              switchOff(t, "fail-get-item");
              switchOn(t, "master", "changed");
              return { read, unlock: await settle(t.service.loginsFor(ORIGIN)) };
            },
          ],
          [
            "the server of the CLI changed",
            (t) => {
              switchOn(t, "master", API_KEY.masterPassword);
              writeFileSync(join(t.userData, DATA, "server"), "https://other.example.test");
              return t.service.loginsFor(ORIGIN);
            },
          ],
          ["dispose", (t) => t.service.dispose()],
        ]);
        // Each twin reads the record file that the other one wrote (one test password: the same keys).
        const [typescript, rustTwin] = restarted;
        const swapped: [Twin, Twin] = [
          twinService("typescript", typescript.bin, null),
          twinService("rust", rustTwin.bin, rust),
        ];
        cpSync(join(rustTwin.userData, STORE_FILE), join(swapped[0].userData, STORE_FILE));
        cpSync(join(typescript.userData, STORE_FILE), join(swapped[1].userData, STORE_FILE));
        await same("the file of the other twin", swapped, [
          ["load", load],
          ["status", (t) => t.service.status()],
          ["disconnect", (t) => t.service.disconnect()],
          ["dispose", (t) => t.service.dispose()],
        ]);
      },
      SLOW_TEST_MS,
    );

    it(
      "reports the failed step of an API key connect and removes the CLI data",
      async () => {
        const twins = pair();
        await same("API key failures", twins, [
          ["load", load],
          ["a wrong master password", (t) => connectWithApiKey(t, { masterPassword: "no" })],
          ["a wrong client id", (t) => connectWithApiKey(t, { clientId: "user.other" })],
          [
            "a failed status read",
            (t) => {
              switchOn(t, "fail-status");
              return connectWithApiKey(t);
            },
          ],
          [
            "a key id backfill failure (the unlock runs again)",
            (t) => {
              switchOff(t, "fail-status");
              switchOn(t, "backfill-once");
              return connectWithApiKey(t);
            },
          ],
          ["the stored key is used", (t) => t.service.loginsFor(ORIGIN)],
          [
            "a new connect replaces the first",
            async (t) => {
              switchOn(t, "sleep-unlock", "1");
              const first = await Effect.runPromise(t.service.connectWithApiKey({ serverUrl: SERVER, ...API_KEY }));
              await ran(t, "unlock");
              const second = await connectWithApiKey(t, { serverUrl: `${SERVER}/second` });
              switchOff(t, "sleep-unlock");
              return { first, second };
            },
          ],
          ["disconnect", (t) => t.service.disconnect()],
          ["dispose", (t) => t.service.dispose()],
        ]);
      },
      SLOW_TEST_MS,
    );

    it(
      "stops a running CLI call on disconnect",
      async () => {
        const twins = pair();
        await same("stop", twins, [
          ["load", load],
          ["connect", (t) => t.service.connect(SESSION)],
          [
            "disconnect while the items are read",
            async (t) => {
              switchOn(t, "sleep-list-items", "20");
              const read = Effect.runPromise(Effect.result(t.service.loginsFor(ORIGIN)));
              await ran(t, "list items");
              const started = Date.now();
              const status = await Effect.runPromise(t.service.disconnect());
              const result = await read;
              switchOff(t, "sleep-list-items");
              return {
                status,
                read: Result.isFailure(result) ? messageOf(result.failure) : "read",
                quick: Date.now() - started < 10_000,
              };
            },
          ],
          ["dispose", (t) => t.service.dispose()],
        ]);
      },
      SLOW_TEST_MS,
    );

    it(
      "stops a connect in the background on dispose",
      async () => {
        const twins = pair();
        await same("dispose", twins, [
          ["load", load],
          [
            "dispose while the CLI unlocks",
            async (t) => {
              switchOn(t, "sleep-unlock", "20");
              const status = await Effect.runPromise(t.service.connectWithApiKey({ serverUrl: SERVER, ...API_KEY }));
              await ran(t, "unlock");
              const started = Date.now();
              await Effect.runPromise(t.service.dispose());
              switchOff(t, "sleep-unlock");
              return { status, quick: Date.now() - started < 10_000 };
            },
          ],
        ]);
      },
      SLOW_TEST_MS,
    );
  },
);

describe.skipIf(!servicesProbeBinary || process.platform === "win32")("the Rust host on its own", () => {
  const cli = () => {
    const bin = scratch("svc-bw-one-");
    writeCli(bin);
    return bin;
  };
  const probeWith = (bin: string, extra: Record<string, string | undefined> = {}) =>
    new ServicesProbe(servicesProbeBinary as string, {
      CODEBOT_SAFE_STORAGE_TEST_PASSWORD: PASSWORD,
      PATH: `${bin}:/usr/bin:/bin`,
      ...extra,
    });

  it(
    "ends the session after the idle time, like the TypeScript timer",
    async () => {
      const bin = cli();
      const probe = probeWith(bin, { CODEBOT_BW_IDLE_MS: "4000" });
      try {
        const t = twinService("rust", bin, () => Promise.resolve(probe));
        await Effect.runPromise(t.service.load());
        expect((await Effect.runPromise(t.service.connect(SESSION))).connected).toBe(true);
        // Each call gives the session a new idle time.
        await pause(2000);
        expect((await Effect.runPromise(t.service.loginsFor(ORIGIN)))?.map((entry) => entry.id)).toEqual([ITEM, EXACT]);
        await pause(2000);
        expect(t.service.connected()).toBe(true);
        t.events.length = 0;
        await until("the idle timer", () => t.events.length > 0);
        expect(t.events).toEqual([DISCONNECTED]);
        expect(t.service.connected()).toBe(false);
        expect(await Effect.runPromise(t.service.loginsFor(ORIGIN))).toBeNull();
        await Effect.runPromise(t.service.dispose());
      } finally {
        probe.stop();
      }
    },
    SLOW_TEST_MS,
  );

  it(
    "starts again from the record file after the core restarts, and runs in TypeScript when the core fails",
    async () => {
      const bin = cli();
      const path = process.env.PATH;
      process.env.PATH = `${bin}:/usr/bin:/bin`;
      let current = probeWith(bin);
      const eventListeners = new Set<RustEventListener>();
      const statusListeners = new Set<(status: RustBridgeStatus) => void>();
      const attach = (probe: ServicesProbe) =>
        probe.onEvent((event, payload) => {
          for (const listener of eventListeners) listener(event, payload);
        });
      attach(current);
      const client: ServicesEventRpc = {
        request: <T>(method: string, params?: unknown) => current.request<T>(method, params),
        onEvent: (listener) => {
          eventListeners.add(listener);
          return () => eventListeners.delete(listener);
        },
        onStatus: (listener) => {
          statusListeners.add(listener);
          return () => statusListeners.delete(listener);
        },
      };
      const state = (status: RustBridgeStatus) => {
        for (const listener of [...statusListeners]) listener(status);
      };
      try {
        const t = twinService("rust", bin, () => Promise.resolve(client));
        await Effect.runPromise(t.service.load());
        expect(statusListeners.size).toBe(1);
        // A session key lives only in the Rust process.
        expect((await Effect.runPromise(t.service.connect(SESSION))).connected).toBe(true);
        current.stop();
        state("restarting");
        current = probeWith(bin);
        attach(current);
        t.events.length = 0;
        state("ready");
        await until("the new status", () => t.events.length > 0);
        expect(t.events).toEqual([DISCONNECTED]);
        expect(t.service.status()).toEqual(DISCONNECTED);
        // The new process keeps an API key in the record file.
        await connectWithApiKey(t);
        expect(t.service.status()).toEqual({ ...DISCONNECTED, connected: true, serverUrl: SERVER });
        // The core fails for good: TypeScript reads the record file that Rust wrote and goes on with it.
        current.stop();
        t.events.length = 0;
        rmSync(join(bin, "log"), { force: true });
        state("failed");
        await until("the TypeScript status", () => t.events.length > 0);
        expect(statusListeners.size).toBe(0);
        expect(eventListeners.size).toBe(0);
        expect(t.events).toEqual([{ ...DISCONNECTED, connected: true, serverUrl: SERVER }]);
        const logins = await Effect.runPromise(t.service.loginsFor(ORIGIN));
        expect(logins?.map((entry) => entry.id)).toEqual([ITEM, EXACT]);
        // TypeScript ran the CLI with the CLI data that Rust made: signed in, so only an unlock.
        expect(
          readFileSync(join(bin, "log"), "utf8")
            .split("\n")
            .filter(Boolean)
            .map((line) => line.split("|")[0]),
        ).toEqual([
          "status",
          "unlock --passwordenv BW_PASSWORD --raw",
          "sync",
          "list folders",
          "sync",
          `list items --folderid ${FOLDER}`,
        ]);
        await Effect.runPromise(t.service.dispose());
      } finally {
        process.env.PATH = path;
        current.stop();
      }
    },
    SLOW_TEST_MS,
  );

  it(
    "stays in TypeScript when Rust has no key",
    async () => {
      const bin = cli();
      const probe = probeWith(bin, { CODEBOT_SAFE_STORAGE_TEST_PASSWORD: undefined });
      const requests: string[] = [];
      const client: ServicesEventRpc = {
        request: <T>(method: string, params?: unknown) => {
          requests.push(method);
          return probe.request<T>(method, params);
        },
        onEvent: (listener) => probe.onEvent(listener),
      };
      try {
        const t = twinService("rust", bin, () => Promise.resolve(client));
        await Effect.runPromise(t.service.load());
        expect(requests).toEqual(["services:secretStorage.prepare"]);
        expect(t.service.status()).toEqual(DISCONNECTED);
        expect(await Effect.runPromise(t.service.loginsFor(ORIGIN))).toBeNull();
        await Effect.runPromise(t.service.dispose());
      } finally {
        probe.stop();
      }
    },
    SLOW_TEST_MS,
  );
});

// The app's own connection: `getRustBridge()` starts the codebot-core sidecar, which serves `services:bw.host.*` and
// sends their events (`register_bitwarden` in `crates/core/src/domain_endpoints.rs`). Build it with
// `cargo build -p codebot-core` (found in CARGO_TARGET_DIR). Electron has no key in this case (`keyAvailable: false`),
// so both twins seal the record with the app's key file, and the core never reads a Keychain item.
const coreTarget = process.env.CARGO_TARGET_DIR ?? "";
const coreBinary = join(coreTarget, "debug", "codebot-core");
const coreBuilt = coreTarget !== "" && existsSync(coreBinary);

describe.skipIf(!coreBuilt || process.platform === "win32")("the Bitwarden host in the codebot-core sidecar", () => {
  it(
    "works like the TypeScript service through the app's core connection",
    async () => {
      const binaries = scratch("svc-bw-core-");
      const typescriptBin = join(binaries, "typescript");
      const coreBin = join(binaries, "core");
      writeCli(typescriptBin);
      writeCli(coreBin);
      const path = process.env.PATH;
      process.env.PATH = `${typescriptBin}:/usr/bin:/bin`;
      const client = new RustBridgeClient({
        command: coreBinary,
        env: { ...process.env, PATH: `${coreBin}:/usr/bin:/bin` },
      });
      const requests: string[] = [];
      const noted: ServicesEventRpc = {
        request: <T>(method: string, params?: unknown, options?: RequestOptions) => {
          requests.push(method);
          return client.request<T>(method, params, options);
        },
        onEvent: (listener) => client.onEvent(listener),
        onStatus: (listener) => client.onStatus(listener),
      };
      try {
        await client.start();
        const twins: [Twin, Twin] = [
          twinService("typescript", typescriptBin, null, undefined, false),
          twinService("rust", coreBin, () => Promise.resolve(noted), undefined, false),
        ];
        await same(
          "core",
          twins,
          [
            ["load", (t) => t.service.load()],
            ["connect with an API key (the key file is made)", (t) => connectWithApiKey(t)],
            ["logins", (t) => t.service.loginsFor(ORIGIN)],
            ["password", (t) => t.service.secretFor(ITEM, ORIGIN, "password")],
            ["one-time code", (t) => t.service.secretFor(ITEM, ORIGIN, "totp")],
            [
              "a failed read ends the session",
              (t) => {
                switchOn(t, "fail-get-item");
                return t.service.secretFor(ITEM, ORIGIN, "password");
              },
            ],
            [
              "the next read unlocks again",
              (t) => {
                switchOff(t, "fail-get-item");
                return t.service.loginsFor(ORIGIN);
              },
            ],
            ["disconnect", (t) => t.service.disconnect()],
            ["dispose", (t) => t.service.dispose()],
          ],
          ["bitwarden-connector", "secret-storage"],
        );
        // Both twins made the key file (the record was `obk1` on both, see `filesOf`); the Rust twin ran in the core.
        for (const t of twins) expect(existsSync(join(t.userData, SECRET_STORAGE_KEY_FILE)), t.name).toBe(true);
        expect(requests).toEqual(
          expect.arrayContaining([
            "services:secretStorage.prepare",
            "services:bw.host.load",
            "services:bw.host.connectWithApiKey",
            "services:bw.host.loginsFor",
            "services:bw.host.secretFor",
            "services:bw.host.disconnect",
            "services:bw.host.dispose",
          ]),
        );
      } finally {
        process.env.PATH = path;
        await client.stop();
      }
    },
    SLOW_TEST_MS,
  );
});
