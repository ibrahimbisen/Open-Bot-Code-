// biome-ignore-all lint/suspicious/noExplicitAny: files and records are read back as untyped JSON.
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test feeds JSON fixture values to typed functions; the compared outcome is the check.
// biome-ignore-all lint/plugin: the twins compare untyped outcomes, files and records; the equal views are the check.
// The app's secret cipher, the custom agent store and the connector stores in TypeScript and in Rust, side by side.
//   - The fake safeStorage (test-support/fake-safe-storage.ts) gives the bytes and texts of real Electron 45 on macOS
//     (crates/os/tests/fixtures/safe_storage/electron-macos.json, recorded with a throwaway app name). The Rust
//     cipher gives the same bytes (crates/os/tests/safe_storage_electron.rs), so both sides are checked against
//     Electron itself.
//   - With the services-probe binary (CODEBOT_SAFE_STORAGE_TEST_PASSWORD gives Rust the same test keys as the fake),
//     each case runs twice through the TS call sites: once in TypeScript only, once with the Rust services source.
//     The results, errors, store state and files must be the same: byte for byte where the cipher is deterministic
//     (macOS and Linux safeStorage), else after each file is opened with its own TypeScript cipher (Windows, the
//     key file), which also shows that TypeScript reads what Rust wrote.
//   - When Rust has no key (a denied Keychain prompt), the stores run their TypeScript code.
// Build the probe: `cargo build -p codebot-services --bin services-probe` (CARGO_TARGET_DIR or
// CODEBOT_SERVICES_PROBE_BIN).
import { existsSync, mkdtempSync, readFileSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { CUSTOM_AGENT_LIMITS, type SaveCustomAgentInput } from "@codebot/contracts/ipc";
import { Effect, Result } from "effect";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { BitwardenConnectorStore } from "../bitwarden-connector-store";
import { CustomAgentStore } from "../custom-agent-store";
import { GitHubConnectorStore } from "../github-connector-store";
import { OnePasswordConnectorStore } from "../onepassword-connector-store";
import {
  createSecretStorage,
  SECRET_STORAGE_KEY_FILE,
  type SecretStorage,
  type SecretStorageCipher,
} from "../secret-storage-cipher";
import type { ServicesSource } from "./services";
import { type FakeElectron, type FakeElectronOptions, fakeElectron, wtf8 } from "./test-support/fake-safe-storage";
import { ServicesProbe, servicesProbeBinary } from "./test-support/services-probe";

// The secret storage gets its Electron parts from each test (`electron` option); nothing else may reach Electron.
vi.mock("electron", () => ({ app: {}, safeStorage: {} }));

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const electronMac = JSON.parse(
  readFileSync(join(root, "crates/os/tests/fixtures/safe_storage/electron-macos.json"), "utf8"),
) as {
  password: string;
  beforeReady: { available: boolean; encrypt: { error: string }; decrypt: { error: string } };
  encrypt: { plain: string; value: string }[];
  decrypt: Record<string, { blob: string; value?: string; error?: string }>;
  loneSurrogate: { value: string };
};

const PASSWORD = "secret stores test password";
const UNAVAILABLE = "Secure storage is not available.";
type Platform = FakeElectronOptions["platform"];
const PLATFORMS: Platform[] = ["darwin", "linux", "win32"];

const scratch = () => realpathSync(mkdtempSync(join(tmpdir(), "svc-secrets-")));

function thrown(run: () => unknown): string | null {
  try {
    run();
    return null;
  } catch (error) {
    return error instanceof Error ? error.message : String(error);
  }
}

function messageOf(error: unknown): string {
  let current = error;
  for (let depth = 0; current && typeof current === "object" && "cause" in current && depth < 5; depth++)
    current = (current as { cause: unknown }).cause;
  return current instanceof Error ? current.message : String(current);
}

const OS_ERROR = /ENOENT|EISDIR|ENOTDIR|EACCES|EPERM|os error|Not a directory|Is a directory|denied/iu;

/** What an Effect gave: its value, or its error tag and text (OS texts differ between Node and Rust: `<os>`). */
async function settle(effect: Effect.Effect<unknown, unknown>): Promise<unknown> {
  const result = await Effect.runPromise(Effect.result(effect));
  if (Result.isSuccess(result)) {
    const value = result.success;
    // `load()` of a connector store gives its read error as a value.
    return value instanceof Error ? { loadError: value.message } : { ok: value ?? null };
  }
  const failure = result.failure as { _tag?: string };
  const message = messageOf(failure);
  return { tag: failure._tag ?? null, error: OS_ERROR.test(message) ? "<os>" : message };
}

describe("the fake safeStorage gives what Electron 45 gives on macOS", () => {
  const fake = fakeElectron({ platform: "darwin", password: electronMac.password, userData: scratch() });

  it("seals to the same bytes", () => {
    for (const { plain, value } of electronMac.encrypt)
      expect(fake.safeStorage.encryptString(plain).toString("base64"), plain).toBe(value);
    // A lone surrogate goes to OSCrypt as WTF-8.
    expect(fake.safeStorage.encryptString("a\ud800b").toString("base64")).toBe(electronMac.loneSurrogate.value);
    expect([...wtf8("a\ud800b")]).toEqual([0x61, 0xed, 0xa0, 0x80, 0x62]);
  });

  it("opens and fails with the same texts", () => {
    for (const [name, item] of Object.entries(electronMac.decrypt)) {
      const blob = Buffer.from(item.blob, "base64");
      if (item.error !== undefined)
        expect(
          thrown(() => fake.safeStorage.decryptString(blob)),
          name,
        ).toBe(item.error);
      else expect(fake.safeStorage.decryptString(blob), name).toBe(item.value);
    }
  });

  it("is not ready before the app is", () => {
    const early = fakeElectron({
      platform: "darwin",
      password: electronMac.password,
      userData: scratch(),
      ready: false,
    });
    expect(early.safeStorage.isEncryptionAvailable()).toBe(electronMac.beforeReady.available);
    expect(thrown(() => early.safeStorage.encryptString("x"))).toBe(electronMac.beforeReady.encrypt.error);
    expect(thrown(() => early.safeStorage.decryptString(Buffer.from("djEw", "base64")))).toBe(
      electronMac.beforeReady.decrypt.error,
    );
  });
});

// ---- the twins: the same case in TypeScript only and through the Rust source ---------------------------------------

interface Twin {
  userData: string;
  electron: FakeElectron;
  storage: SecretStorage;
  cipher: SecretStorageCipher;
  source: ServicesSource;
}

const typescriptOnly: ServicesSource = () => Promise.resolve(undefined);

function twin(platform: Platform, source: ServicesSource, options: Partial<FakeElectronOptions> = {}): Twin {
  const userData = scratch();
  const electron = fakeElectron({ platform, password: PASSWORD, userData, ...options });
  const storage = createSecretStorage({ keyPath: join(userData, SECRET_STORAGE_KEY_FILE), platform, electron });
  return { userData, electron, storage, cipher: storage.cipher(() => UNAVAILABLE), source };
}

/**
 * A file of a twin: its text when `exact` (deterministic ciphers give the same bytes), else the JSON with each sealed
 * value opened by the twin's own TypeScript cipher. Also the mode on POSIX.
 */
function fileView(t: Twin, name: string, exact: boolean): unknown {
  const path = join(t.userData, name);
  if (!existsSync(path)) return null;
  const mode = process.platform === "win32" ? null : statSync(path).mode & 0o777;
  const text = readFileSync(path, "utf8");
  if (exact) return { mode, text };
  let value: any;
  try {
    value = JSON.parse(text);
  } catch {
    return { mode, text };
  }
  const open = (sealed: string) => {
    try {
      return { opened: t.cipher.decrypt(Buffer.from(sealed, "base64")) };
    } catch (error) {
      return { unreadable: messageOf(error) };
    }
  };
  if (Array.isArray(value?.agents))
    value.agents = value.agents.map((agent: any) =>
      typeof agent?.secret === "string" && agent.secret ? { ...agent, secret: open(agent.secret) } : agent,
    );
  else if (typeof value?.record === "string") value.record = open(value.record);
  return { mode, value };
}

const keyFileOf = (t: Twin) => {
  const path = join(t.userData, SECRET_STORAGE_KEY_FILE);
  return existsSync(path) ? { mode: statSync(path).mode & 0o777, bytes: readFileSync(path, "utf8").length } : null;
};

const agentInput = (id: string, env: [string, string | null][], extra: Partial<SaveCustomAgentInput> = {}) =>
  ({
    id,
    name: `Agent ${id}`,
    command: "agent-cli",
    args: ["--acp", "--flag=1"],
    env: env.map(([name, value]) => ({ name, value })),
    usagePrompt: null,
    ...extra,
  }) as SaveCustomAgentInput;

/** One store of a twin, with what a case compares after each step. */
function agentStore(t: Twin) {
  return new CustomAgentStore({
    path: join(t.userData, "custom-agents.json"),
    cipher: t.cipher,
    resolve: () => Effect.succeed(null),
    rust: t.source,
  });
}

async function agentView(store: CustomAgentStore) {
  return {
    list: await Effect.runPromise(store.list()),
    configs: store.configs(),
    writable: thrown(() => store.assertWritable()),
  };
}

type AgentStep = (store: CustomAgentStore, t: Twin) => Effect.Effect<unknown, unknown> | Promise<unknown> | unknown;

/** A step's outcome: an Effect's (see `settle`), or a plain value, or what it threw. */
async function outcomeOf(run: () => unknown): Promise<unknown> {
  try {
    const value = run();
    return Effect.isEffect(value)
      ? await settle(value as Effect.Effect<unknown, unknown>)
      : { ok: (await value) ?? null };
  } catch (error) {
    return { thrown: messageOf(error) };
  }
}

/** Runs the steps on both twins; after each one the outcome, the store, the file and the key file must agree. */
async function sameAgents(
  label: string,
  pair: [Twin, Twin],
  steps: [string, AgentStep][],
  exact: (step: string) => boolean,
) {
  const stores = pair.map(agentStore) as [CustomAgentStore, CustomAgentStore];
  for (const [name, step] of steps) {
    const views = [];
    for (const [index, t] of pair.entries()) {
      const store = stores[index] as CustomAgentStore;
      views.push({
        outcome: await outcomeOf(() => step(store, t)),
        store: await agentView(store),
        file: fileView(t, "custom-agents.json", exact(name)),
        keyFile: keyFileOf(t),
        madeKeyFile: t.storage.madeKeyFile(),
      });
    }
    expect(views[1], `${label}: ${name}`).toEqual(views[0]);
  }
  return stores;
}

const GITHUB = {
  accessToken: "gho_test_not_real_000000000000000000",
  accessTokenExpiresAt: 1_900_000_000_000,
  refreshToken: "ghr_test_not_real",
  refreshTokenExpiresAt: null,
  login: "octo-test",
  userId: 42,
  avatarUrl: null,
  mcpProxy: { port: 43_210, secret: "s".repeat(40) },
};
const ONEPASSWORD = { token: "ops_test_not_real", accountId: null, connectedAt: 1_700_000_000_123 };
const BITWARDEN = {
  serverUrl: "https://vault.example.test",
  clientId: "user.test-client",
  clientSecret: "client-secret-not-real",
  masterPassword: "pw ünï ✓",
  connectedAt: 1_700_000_000_456,
};

type Kind = "github" | "onepassword" | "bitwarden";
const FILES: Record<Kind, string> = {
  github: "github-connector.json",
  onepassword: "onepassword-connector.json",
  bitwarden: "bitwarden-connector.json",
};

/** The part of the three connector stores that the cases use. */
interface ConnectorStoreLike {
  load(): Effect.Effect<Error | null, unknown>;
  read(): unknown;
  clear(): Effect.Effect<void, unknown>;
}

function connectorStore(kind: Kind, t: Twin): ConnectorStoreLike {
  const path = join(t.userData, FILES[kind]);
  if (kind === "github") return new GitHubConnectorStore(path, t.cipher, t.source) as unknown as ConnectorStoreLike;
  if (kind === "onepassword") return new OnePasswordConnectorStore(path, t.cipher, t.source);
  return new BitwardenConnectorStore(path, t.cipher, t.source);
}

/** Writes `record` with the store's own `write` (the 1Password and Bitwarden stores take `current`). */
function writeRecord(
  store: ConnectorStoreLike,
  record: unknown,
  current: () => boolean = () => true,
): Effect.Effect<unknown, unknown> {
  if (store instanceof GitHubConnectorStore) return store.write(record as never);
  if (store instanceof OnePasswordConnectorStore) return store.write(record as never, current);
  return (store as BitwardenConnectorStore).write(record as never, current);
}

type ConnectorStep = (store: ConnectorStoreLike, t: Twin) => Effect.Effect<unknown, unknown> | unknown;

async function sameConnector(
  label: string,
  kind: Kind,
  pair: [Twin, Twin],
  steps: [string, ConnectorStep][],
  exact: (step: string) => boolean,
) {
  const stores = pair.map((t) => connectorStore(kind, t));
  for (const [name, step] of steps) {
    const views = [];
    for (const [index, t] of pair.entries()) {
      const store = stores[index] as ConnectorStoreLike;
      views.push({
        outcome: await outcomeOf(() => step(store, t)),
        record: store.read(),
        file: fileView(t, FILES[kind], exact(name)),
        keyFile: keyFileOf(t),
      });
    }
    expect(views[1], `${label}: ${name}`).toEqual(views[0]);
  }
}

describe.skipIf(!servicesProbeBinary)("secret stores in Rust (services-probe)", () => {
  let probe: ServicesProbe | undefined;
  let keyless: ServicesProbe | undefined;
  let rust: ServicesSource = typescriptOnly;
  let rustWithoutKey: ServicesSource = typescriptOnly;
  const requests: string[] = [];

  beforeAll(() => {
    const binary = servicesProbeBinary as string;
    const withKey = new ServicesProbe(binary, { CODEBOT_SAFE_STORAGE_TEST_PASSWORD: PASSWORD });
    const withoutKey = new ServicesProbe(binary, { CODEBOT_SAFE_STORAGE_TEST_PASSWORD: undefined });
    probe = withKey;
    keyless = withoutKey;
    // Every Rust call is noted, so that a case can show it ran in Rust (and not in the TypeScript fallback).
    const noted = (target: ServicesProbe) => ({
      request: <T>(method: string, params?: unknown) => {
        requests.push(method);
        return target.request<T>(method, params);
      },
    });
    rust = () => Promise.resolve(noted(withKey));
    rustWithoutKey = () => Promise.resolve(noted(withoutKey));
  });
  afterAll(() => {
    probe?.stop();
    keyless?.stop();
  });

  const pairOf = (platform: Platform, options: Partial<FakeElectronOptions> = {}): [Twin, Twin] => [
    twin(platform, typescriptOnly, options),
    twin(platform, rust, options),
  ];
  const exactSafeStorage = (platform: Platform) => () => platform !== "win32";

  describe.each(PLATFORMS)("the secret cipher on %s", (platform) => {
    /** A `services:secretStorage.*` call for the cipher of `t`: its value, or the error text the TS cipher throws. */
    const remote = async (t: Twin, method: string, extra: Record<string, unknown> = {}) => {
      const result = await (probe as ServicesProbe).request<any>(method, { storage: t.cipher.rust.params(), ...extra });
      if (result.keyFileMade) t.cipher.rust.keyFileMade(result.keyFileMade);
      return "error" in result ? { error: result.error } : { value: result.value };
    };
    const local = (run: () => unknown) => {
      try {
        const value = run();
        return { value: Buffer.isBuffer(value) ? value.toString("base64") : value };
      } catch (error) {
        return { error: messageOf(error) };
      }
    };
    const TEXTS = ["", "a", "hello secret", "ünïcødé ✓ 😀", '{"values":{"K":"v"}}'];
    const BLOBS = ["", "cGxhaW4=", "djEw", "djExAAAAAAAAAAAAAAAAAAAAAAA=", "b2JrMQAAAA=="];

    it.each([{}, { keyAvailable: false }, { ready: false }] as Partial<FakeElectronOptions>[])(
      "decides and fails like the TypeScript cipher (%o)",
      async (options) => {
        // Separate folders: each side makes its own key file, in the same cases.
        const [ts, rs] = pairOf(platform, options);
        const steps: [string, () => unknown, () => Promise<unknown>][] = [
          ["canPersist", () => ts.cipher.canPersist(), () => remote(rs, "services:secretStorage.canPersist")],
          ...TEXTS.map((text): [string, () => unknown, () => Promise<unknown>] => [
            `encrypt ${text}`,
            () => ts.cipher.encrypt(text),
            () => remote(rs, "services:secretStorage.encrypt", { value: text }),
          ]),
          ...BLOBS.map((blob): [string, () => unknown, () => Promise<unknown>] => [
            `decrypt ${blob}`,
            () => ts.cipher.decrypt(Buffer.from(blob, "base64")),
            () => remote(rs, "services:secretStorage.decrypt", { value: blob }),
          ]),
        ];
        for (const [name, inTypeScript, inRust] of steps) {
          const mine = local(inTypeScript);
          const theirs = (await inRust()) as { value?: unknown; error?: string };
          const label = `${platform} ${JSON.stringify(options)} ${name}`;
          expect("error" in theirs ? theirs.error : null, label).toBe("error" in mine ? mine.error : null);
          // Deterministic sealing (macOS and Linux safeStorage): the same bytes.
          if (name.startsWith("encrypt") && platform !== "win32" && !keyFileOf(ts) && "value" in mine)
            expect(theirs.value, label).toBe(mine.value);
          if (!name.startsWith("encrypt")) expect(theirs.value, label).toEqual(mine.value);
          expect(keyFileOf(rs), `${label}: key file`).toEqual(keyFileOf(ts));
          expect(rs.storage.madeKeyFile(), `${label}: madeKeyFile`).toBe(ts.storage.madeKeyFile());
        }
      },
    );

    it.each([{}, { keyAvailable: false }] as Partial<FakeElectronOptions>[])(
      "opens what the TypeScript cipher sealed and the other way round (%o)",
      async (options) => {
        // One folder: the same key file on both sides when there is one.
        const t = twin(platform, rust, options);
        for (const text of TEXTS) {
          const sealed = await remote(t, "services:secretStorage.encrypt", { value: text });
          if ("error" in sealed) {
            expect(local(() => t.cipher.encrypt(text))).toEqual(sealed);
            continue;
          }
          expect(t.cipher.decrypt(Buffer.from(sealed.value as string, "base64")), text).toBe(text);
          const back = await remote(t, "services:secretStorage.decrypt", {
            value: t.cipher.encrypt(text).toString("base64"),
          });
          expect(back, text).toEqual({ value: text });
        }
      },
    );
  });

  describe.each(PLATFORMS)("custom agents on %s", (platform) => {
    it("saves, keeps, merges and removes like TypeScript", async () => {
      requests.length = 0;
      const pair = pairOf(platform);
      const steps: [string, AgentStep][] = [
        ["load without a file", (s) => s.load()],
        [
          "save with values",
          (s) =>
            s.save(
              agentInput("custom-a", [
                ["API_KEY", "sk-test-1"],
                ["B", "two"],
              ]),
            ),
        ],
        [
          "save keeping the sealed values",
          (s) =>
            s.save(
              agentInput("custom-a", [
                ["API_KEY", null],
                ["B", null],
              ]),
            ),
        ],
        [
          "save with one new value",
          (s) =>
            s.save(
              agentInput(
                "custom-a",
                [
                  ["API_KEY", null],
                  ["C", "three"],
                ],
                { usagePrompt: "Use it for tests." },
              ),
            ),
        ],
        ["save without values", (s) => s.save(agentInput("custom-b", []))],
        ["save with a missing value", (s) => s.save(agentInput("custom-c", [["MISSING", null]]))],
        ["check env", (s) => s.checkEnv([{ name: "API_KEY", value: null }], "custom-a")],
        ["remove", (s) => s.remove("custom-b")],
        ["remove an unknown id", (s) => s.remove("custom-unknown")],
        ["load again", (s) => s.load()],
      ];
      await sameAgents(platform, pair, steps, exactSafeStorage(platform));
      expect(requests).toContain("services:agents.save");
      expect(requests).not.toContain("services:secretStorage.encrypt");
      // Each reads what the other wrote.
      const [ts, rs] = pair;
      const crossTs = agentStore({ ...ts, userData: rs.userData, source: typescriptOnly });
      const crossRs = agentStore({ ...rs, userData: ts.userData });
      await Effect.runPromise(crossTs.load());
      await Effect.runPromise(crossRs.load());
      expect(crossTs.configs()).toEqual(crossRs.configs());
      expect(crossTs.configs().find((c) => c.id === "custom-a")?.env).toEqual([
        { name: "API_KEY", value: "sk-test-1" },
        { name: "C", value: "three" },
      ]);
    });

    it("refuses what TypeScript refuses", async () => {
      const pair = pairOf(platform);
      for (const t of pair)
        writeFileSync(join(t.userData, "custom-agents.json"), JSON.stringify({ version: 2, agents: [] }));
      await sameAgents(
        `${platform} newer file`,
        pair,
        [
          ["load a newer file", (s) => s.load()],
          ["save", (s) => s.save(agentInput("custom-a", []))],
          ["remove", (s) => s.remove("custom-a")],
        ],
        () => true,
      );
      const full = pairOf(platform);
      const many: [string, AgentStep][] = Array.from({ length: CUSTOM_AGENT_LIMITS.agents + 1 }, (_, index) => [
        `save ${index}`,
        (s) => s.save(agentInput(`custom-${index}`, [])),
      ]);
      await sameAgents(`${platform} too many`, full, many, () => true);
    });

    it("reads files that are not quite what it writes", async () => {
      const pair = pairOf(platform);
      for (const t of pair) {
        const sealed = t.cipher.encrypt(JSON.stringify({ values: { K: "v", EXTRA: "x" } })).toString("base64");
        const file = {
          version: 1.0,
          extra: true,
          agents: [
            // Keys in another order, an extra key, no `secret`, a usage prompt with spaces.
            { secret: sealed, envNames: ["K"], args: [], command: "a", name: "A", id: "custom-a", other: 1 },
            { id: "custom-b", name: "B", command: "b", args: ["x"], envNames: [], usagePrompt: "  Trim me.  " },
            // A secret that does not open: its values are null.
            { id: "custom-c", name: "C", command: "c", args: [], envNames: ["K"], secret: "djEwAAAA" },
          ],
        };
        const text = JSON.stringify(file, null, 1).replace('"version": 1,', '"version": 1.0,');
        writeFileSync(join(t.userData, "custom-agents.json"), `${text}\n`);
      }
      await sameAgents(
        `${platform} other files`,
        pair,
        [
          ["load", (s) => s.load()],
          ["rewrite through a save", (s) => s.save(agentInput("custom-d", []))],
        ],
        () => platform !== "win32",
      );
    });
  });

  it("uses the key file like TypeScript when safeStorage has no key", async () => {
    // macOS: the Keychain gave Electron no key. Linux: no keyring (basic text).
    for (const [platform, options] of [
      ["darwin", { keyAvailable: false }],
      ["linux", { password: "" }],
    ] as [Platform, Partial<FakeElectronOptions>][]) {
      const pair: [Twin, Twin] = [twin(platform, typescriptOnly, options), twin(platform, rust, options)];
      await sameAgents(
        `${platform} key file`,
        pair,
        [
          ["load", (s) => s.load()],
          ["save with values", (s) => s.save(agentInput("custom-a", [["K", "v"]]))],
          ["load again", (s) => s.load()],
        ],
        () => false,
      );
      expect(pair[1].storage.madeKeyFile()).toBe(true);
    }
  });

  it("has no secure storage on Windows without a key, like TypeScript", async () => {
    const pair: [Twin, Twin] = [
      twin("win32", typescriptOnly, { keyAvailable: false }),
      twin("win32", rust, { keyAvailable: false }),
    ];
    await sameAgents(
      "win32 no key",
      pair,
      [
        ["save with values", (s) => s.save(agentInput("custom-a", [["K", "v"]]))],
        ["save without values", (s) => s.save(agentInput("custom-a", []))],
      ],
      () => true,
    );
  });

  it("runs the TypeScript code when Rust has no key", async () => {
    requests.length = 0;
    const pair: [Twin, Twin] = [twin("darwin", typescriptOnly), twin("darwin", rustWithoutKey)];
    await sameAgents(
      "no key in Rust",
      pair,
      [
        ["save with values", (s) => s.save(agentInput("custom-a", [["K", "v"]]))],
        ["load", (s) => s.load()],
      ],
      () => true,
    );
    // Rust was asked for its key once, then left alone.
    expect(requests).toEqual(["services:secretStorage.prepare"]);
  });

  describe.each(PLATFORMS)("connector stores on %s", (platform) => {
    it.each([
      ["github", GITHUB],
      ["onepassword", ONEPASSWORD],
      ["bitwarden", BITWARDEN],
    ] as [Kind, unknown][])("%s writes, reads and clears like TypeScript", async (kind, record) => {
      requests.length = 0;
      const pair = pairOf(platform);
      await sameConnector(
        `${platform} ${kind}`,
        kind,
        pair,
        [
          ["load without a file", (s) => s.load()],
          ["write", (s) => writeRecord(s, record)],
          ["load", (s) => s.load()],
          ["load in a new store", (_s, t) => connectorStore(kind, t).load()],
          ["clear", (s) => s.clear()],
          ["clear again", (s) => s.clear()],
          ["load after clear", (s) => s.load()],
        ],
        exactSafeStorage(platform),
      );
      expect(requests).toContain("services:connectors.write");
      // TypeScript reads what Rust wrote.
      const [ts, rs] = pair;
      await Effect.runPromise(writeRecord(connectorStore(kind, rs), record));
      const reader = connectorStore(kind, { ...ts, userData: rs.userData, source: typescriptOnly });
      expect(await Effect.runPromise(reader.load())).toBeNull();
      expect(reader.read()).toEqual(record);
    });

    it.each(["github", "onepassword", "bitwarden"] as Kind[])("%s fails on bad files like TypeScript", async (kind) => {
      const pair = pairOf(platform);
      const put = (text: string) => (_s: unknown, t: Twin) => writeFileSync(join(t.userData, FILES[kind]), text);
      const sealedWith = (plain: string) => (_s: unknown, t: Twin) =>
        writeFileSync(
          join(t.userData, FILES[kind]),
          JSON.stringify({ version: 1, record: t.cipher.encrypt(plain).toString("base64") }),
        );
      const plain: [string, ConnectorStep][] = [
        ["not JSON", put("{")],
        ["load not JSON", (s) => s.load()],
        ["version 2", put('{"version":2,"record":"x"}')],
        ["load version 2", (s) => s.load()],
        ["not sealed", put('{"version":1,"record":"cGxhaW4="}')],
        ["load not sealed", (s) => s.load()],
        ["too large", put(`{"version":1,"record":"${"A".repeat(70_000)}"}`)],
        ["load too large", (s) => s.load()],
      ];
      const sealedSteps: [string, ConnectorStep][] = [
        ["a record of another kind", sealedWith('{"token":"t","accountId":"a","connectedAt":1,"x":[]}')],
        ["load another kind", (s) => s.load()],
        ["a record without a nullable key", sealedWith('{"accessToken":"t","login":"l","userId":1}')],
        ["load without a nullable key", (s) => s.load()],
        ["a record with extra keys", sealedWith(JSON.stringify({ zz: 1, ...(record(kind) as object), aa: 2 }))],
        ["load extra keys", (s) => s.load()],
        [
          "version 1.0 with spaces",
          (_s, t) => {
            const sealed = t.cipher.encrypt(JSON.stringify(record(kind))).toString("base64");
            writeFileSync(join(t.userData, FILES[kind]), `{ "version": 1.0, "record": "${sealed}" }`);
          },
        ],
        ["load version 1.0", (s) => s.load()],
      ];
      // The files written above with fixed text must be the same byte for byte on each platform. A record that the
      // test seals itself has the same bytes in both twins only with a deterministic cipher: macOS "v10". Windows
      // seals with AES-GCM (a random nonce), and on Linux the unsealed record above made the key file ("obk1", also a
      // random nonce), so there the file is compared with its record opened by the twin's own cipher.
      const random = new Set(platform === "darwin" ? [] : sealedSteps.map(([name]) => name));
      await sameConnector(
        `${platform} ${kind} bad files`,
        kind,
        pair,
        [...plain, ...sealedSteps],
        (step) => !random.has(step),
      );
      if (platform === "linux") expect(keyFileOf(pair[0])).not.toBeNull();
    });
  });

  it("drops a record that is no longer current, like TypeScript", async () => {
    for (const kind of ["onepassword", "bitwarden"] as Kind[]) {
      const pair = pairOf("darwin");
      let calls = 0;
      await sameConnector(
        `${kind} current`,
        kind,
        pair,
        [
          ["write when not current", (s) => writeRecord(s, record(kind), () => false)],
          [
            "write that stops being current",
            (s) => {
              calls = 0;
              return writeRecord(s, record(kind), () => calls++ === 0);
            },
          ],
        ],
        () => true,
      );
    }
  });

  it("fails like TypeScript when the folder cannot be made", async () => {
    const pair = pairOf("darwin");
    for (const t of pair) writeFileSync(join(t.userData, "blocker"), "");
    const blocked = (t: Twin): Twin => ({ ...t, userData: join(t.userData, "blocker", "inside") });
    for (const kind of ["github", "onepassword", "bitwarden"] as Kind[]) {
      const outcomes = [];
      for (const t of pair) outcomes.push(await settle(writeRecord(connectorStore(kind, blocked(t)), record(kind))));
      expect(outcomes[1], kind).toEqual(outcomes[0]);
    }
    const agentOutcomes = [];
    for (const t of pair) agentOutcomes.push(await settle(agentStore(blocked(t)).save(agentInput("custom-a", []))));
    expect(agentOutcomes[1]).toEqual(agentOutcomes[0]);
    expect(agentOutcomes[0]).toEqual({ tag: "CustomAgentFailure", error: "<os>" });
  });
});

function record(kind: Kind): unknown {
  return kind === "github" ? GITHUB : kind === "onepassword" ? ONEPASSWORD : BITWARDEN;
}
