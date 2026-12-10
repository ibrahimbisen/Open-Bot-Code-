// biome-ignore-all lint: recorder script, run by hand with bun.
// Records the remote branches (another server) of the scoped connector channels with the real Electron handlers:
//   bun --preload ./crates/connectors/tests/ts/electron-stub.ts crates/connectors/tests/ts/record-remote.ts
// Writes crates/connectors/tests/fixtures/remote.cases.json; `tests/remote_parity.rs` replays it against the Rust port.
// The fake server client answers each route from the case (`answers`); a missing answer fails as "Remote server not
// found." and a decoder failure as `error.remote.unsafeData`, as the Rust test fakes (`tests/common/mod.rs`) do.
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import { bitwardenConnectorIpcHandlers } from "../../../../src/main/ipc/bitwarden-connector-handlers";
import { registerIpcGroup } from "../../../../src/main/ipc/define-ipc-group";
import { onePasswordConnectorIpcHandlers } from "../../../../src/main/ipc/onepassword-connector-handlers";
import { passwordManagersIpcHandlers } from "../../../../src/main/ipc/password-managers-handlers";
import { vaultIpcHandlers } from "../../../../src/main/ipc/vault-handlers";
import { allowedSignInPage } from "../../../../src/main/password-managers/password-managers-service";

interface Case {
  name: string;
  channel: string;
  payload: unknown;
  capabilities: string[];
  answers: Record<string, unknown>;
  csv?: string | null;
}

const SERVER = "s1";
const TRUSTED_EVENT = { senderFrame: { url: "codebot-app://app/index.html" } };
const handlers = (globalThis as Record<string, unknown>).__connectorHandlers as Map<
  string,
  (event: unknown, payload: unknown) => unknown
>;
const shell = (globalThis as Record<string, unknown>).__connectorShell as { clipboard: string[]; file: string | null };

let current: Case;
const calls: unknown[] = [];
const links: string[] = [];

const remoteServers = {
  supportsCapability: (serverId: string, capability: string) =>
    serverId === SERVER && current.capabilities.includes(capability),
  request: <T>(serverId: string, path: string, decoder: (value: unknown) => T, init?: { body?: unknown }) =>
    Effect.suspend(() => {
      calls.push({ path, body: init?.body ?? null });
      if (serverId !== SERVER || !(path in current.answers))
        return Effect.fail({ cause: new Error("Remote server not found.") });
      try {
        return Effect.succeed(decoder(current.answers[path]));
      } catch {
        return Effect.fail({ cause: new Error(sourceText("error.remote.unsafeData")) });
      }
    }),
};

const localOnly = new Proxy(
  {},
  {
    get: () => () => {
      throw new Error("the local branch is not recorded here");
    },
  },
);

registerIpcGroup(
  "vault",
  vaultIpcHandlers({
    vault: localOnly as never,
    getMainWindow: () => null,
    translate: ((key: string) => key) as never,
    remoteServers: remoteServers as never,
  }).vault,
);
registerIpcGroup(
  "passwordManagers",
  passwordManagersIpcHandlers({
    passwordManagers: {
      ...(localOnly as object),
      signInPage: (manager: string, status?: { signInUrl: string | null }) =>
        manager === "protonpass" ? allowedSignInPage(status?.signInUrl ?? null, ["account.proton.me"]) : null,
    } as never,
    remoteServers: remoteServers as never,
    openExternal: async (url: string) => {
      links.push(url);
    },
  }).passwordManagers,
);
registerIpcGroup(
  "bitwardenConnector",
  bitwardenConnectorIpcHandlers({ bitwardenConnector: localOnly as never, remoteServers: remoteServers as never })
    .bitwardenConnector,
);
registerIpcGroup(
  "onePasswordConnector",
  onePasswordConnectorIpcHandlers({ onePasswordConnector: localOnly as never, remoteServers: remoteServers as never })
    .onePasswordConnector,
);

const scoped = (payload: unknown) => ({ serverId: SERVER, payload });
const login = { id: "l1", kind: "login", website: "https://a.test", username: "ann", notes: "", hasPassword: true };
const card = {
  id: "c1",
  kind: "card",
  label: "Visa",
  nameOnCard: "Ann",
  brand: "visa",
  last4: "4242",
  expMonth: 4,
  expYear: 2030,
  billingContactId: null,
  fillSites: ["https://shop.test"],
};
const contact = {
  id: "p1",
  kind: "contact",
  label: "Home",
  fullName: "Ann",
  address: "1 Road",
  address2: "",
  city: "Town",
  region: "",
  postalCode: "1000",
  country: "NL",
  phone: "",
  email: "ann@a.test",
};
const apiKey = { id: "k1", kind: "apiKey", name: "OPENAI_KEY", notes: "n", hasKey: true };
const state = (items: unknown[]) => ({ status: "ready", items });
const proton = {
  manager: "protonpass",
  state: "signing-in",
  step: "browser",
  methods: ["browser", "key", "magic"],
  signInUrl: "https://account.proton.me/login?x=1",
  vaultNames: ["Personal"],
  loginCount: null,
  expiresAt: 1700000000000,
  error: null,
  errorCode: "other",
};
const CSV =
  "url,username,password,totp\nhttps://a.test,ann,pw-123456,JBSWY3DPEHPK3PXP\nhttps://b.test,bob,pw-654321,\n";

const CASES: Case[] = [
  { name: "vault list unsupported", channel: "vault:host-list", payload: scoped(null), capabilities: [], answers: {} },
  {
    name: "vault list v1",
    channel: "vault:host-list",
    payload: scoped(null),
    capabilities: ["vault-v1"],
    answers: { "/v1/admin/vault/list": state([login, card, { ...contact, addedBy: "Bob" }]) },
  },
  {
    name: "vault list v4 scoped",
    channel: "vault:host-list",
    payload: scoped(null),
    capabilities: ["vault-v1", "vault-v2", "vault-v3", "vault-v4"],
    answers: {
      "/v1/admin/vault/v4/list": state([
        { ...login, hasTwoStep: true, agents: ["a1"], addedBy: "Ann" },
        { ...apiKey, agents: [] },
      ]),
    },
  },
  {
    name: "vault list v2 secret in answer",
    channel: "vault:host-list",
    payload: scoped(null),
    capabilities: ["vault-v2"],
    answers: { "/v1/admin/vault/v2/list": state([{ ...login, password: "leak" }]) },
  },
  {
    name: "vault list v3 bad card",
    channel: "vault:host-list",
    payload: scoped(null),
    capabilities: ["vault-v3"],
    answers: { "/v1/admin/vault/v3/list": state([{ ...card, last4: "42a2" }]) },
  },
  {
    name: "vault list v3 bad status",
    channel: "vault:host-list",
    payload: scoped(null),
    capabilities: ["vault-v3"],
    answers: { "/v1/admin/vault/v3/list": { status: "open", items: [] } },
  },
  {
    name: "vault list no answer",
    channel: "vault:host-list",
    payload: scoped(null),
    capabilities: ["vault-v1"],
    answers: {},
  },
  {
    name: "vault save login v3",
    channel: "vault:host-save",
    payload: scoped({
      kind: "login",
      id: null,
      website: " a.test ",
      username: " ann ",
      notes: "",
      password: "pw-abc",
      twoStepKey: "jbsw y3dp ehpk 3pxp",
    }),
    capabilities: ["vault-v3"],
    answers: { "/v1/admin/vault/v3/save": state([{ ...login, hasTwoStep: true }]) },
  },
  {
    name: "vault save api key v4 scoped",
    channel: "vault:host-save",
    payload: scoped({
      kind: "apiKey",
      id: null,
      name: "MY_KEY",
      notes: " n ",
      key: "sk-1",
      agents: ["a1", "a1", "a2"],
    }),
    capabilities: ["vault-v4"],
    answers: { "/v1/admin/vault/v4/save": state([{ ...apiKey, agents: ["a1", "a2"] }]) },
  },
  {
    name: "vault save card v1",
    channel: "vault:host-save",
    payload: scoped({
      kind: "card",
      id: "c1",
      label: "Visa",
      nameOnCard: "Ann",
      expMonth: 4,
      expYear: 2030,
      billingContactId: null,
      number: "4242 4242 4242 4242",
      securityCode: "123",
      fillSites: ["https://shop.test"],
      agents: null,
    }),
    capabilities: ["vault-v1"],
    answers: { "/v1/admin/vault/save": state([card]) },
  },
  {
    name: "vault save contact v2",
    channel: "vault:host-save",
    payload: scoped({ kind: "contact", id: null, ...contact, id2: 1, country: "nl" }),
    capabilities: ["vault-v2"],
    answers: { "/v1/admin/vault/v2/save": state([contact]) },
  },
  {
    name: "vault save bad kind",
    channel: "vault:host-save",
    payload: scoped({ kind: "note" }),
    capabilities: ["vault-v4"],
    answers: {},
  },
  {
    name: "vault save unsupported",
    channel: "vault:host-save",
    payload: scoped({ kind: "apiKey", id: null, name: "MY_KEY", notes: "", key: "sk-1" }),
    capabilities: ["connectors-v1"],
    answers: {},
  },
  {
    name: "vault delete v2",
    channel: "vault:host-delete",
    payload: scoped("l1"),
    capabilities: ["vault-v2"],
    answers: { "/v1/admin/vault/v2/delete": state([]) },
  },
  {
    name: "vault delete bad id",
    channel: "vault:host-delete",
    payload: scoped(" "),
    capabilities: ["vault-v2"],
    answers: {},
  },
  {
    name: "vault reveal v3",
    channel: "vault:host-reveal",
    payload: scoped({ id: "l1", field: "password" }),
    capabilities: ["vault-v3"],
    answers: { "/v1/admin/vault/v3/reveal": { value: "pw-remote-1" } },
  },
  {
    name: "vault reveal bad answer",
    channel: "vault:host-reveal",
    payload: scoped({ id: "c1", field: "securityCode" }),
    capabilities: ["vault-v1"],
    answers: { "/v1/admin/vault/reveal": { value: 123 } },
  },
  {
    name: "vault copy v4",
    channel: "vault:host-copy",
    payload: scoped({ id: "k1", field: "key" }),
    capabilities: ["vault-v4"],
    answers: { "/v1/admin/vault/v4/reveal": { value: "sk-remote-2" } },
  },
  {
    name: "vault codes v2",
    channel: "vault:host-codes",
    payload: scoped(null),
    capabilities: ["vault-v2"],
    answers: {},
  },
  {
    name: "vault codes v4 only",
    channel: "vault:host-codes",
    payload: scoped(null),
    capabilities: ["vault-v4"],
    answers: {},
  },
  {
    name: "vault codes v3",
    channel: "vault:host-codes",
    payload: scoped(null),
    capabilities: ["vault-v3"],
    answers: {
      "/v1/admin/vault/v3/codes": { codes: [{ id: "l1", code: "123456", period: 30, remainingMs: 1200, extra: 1 }] },
    },
  },
  {
    name: "vault codes v3 bad code",
    channel: "vault:host-codes",
    payload: scoped(null),
    capabilities: ["vault-v3"],
    answers: { "/v1/admin/vault/v3/codes": { codes: [{ id: "l1", code: "12a456", period: 30, remainingMs: 1 }] } },
  },
  {
    name: "vault reset v1",
    channel: "vault:host-reset",
    payload: scoped(null),
    capabilities: ["vault-v1"],
    answers: { "/v1/admin/vault/reset": { status: "unavailable", items: [] } },
  },
  {
    name: "vault import unsupported",
    channel: "vault:host-import-csv",
    payload: scoped(null),
    capabilities: ["vault-v4"],
    answers: {},
    csv: CSV,
  },
  {
    name: "vault import canceled",
    channel: "vault:host-import-csv",
    payload: scoped(null),
    capabilities: ["vault-v4", "vault-import-v1"],
    answers: {},
    csv: null,
  },
  {
    name: "vault import",
    channel: "vault:host-import-csv",
    payload: scoped(null),
    capabilities: ["vault-v4", "vault-import-v1"],
    answers: {
      "/v1/admin/vault/import": { imported: 2, skipped: 0 },
      "/v1/admin/vault/v4/list": state([login]),
    },
    csv: CSV,
  },
  {
    name: "vault import bad csv",
    channel: "vault:host-import-csv",
    payload: scoped(null),
    capabilities: ["vault-v1", "vault-import-v1"],
    answers: {},
    csv: "name,notes\nx,y\n",
  },
  {
    name: "password managers list unsupported",
    channel: "password-managers:host-list",
    payload: scoped(null),
    capabilities: ["vault-v1"],
    answers: {},
  },
  {
    name: "password managers list",
    channel: "password-managers:host-list",
    payload: scoped(null),
    capabilities: ["password-managers-v1"],
    answers: {
      "/v1/admin/password-managers/list": {
        managers: [
          proton,
          { ...proton, manager: "lastpass" },
          { ...proton, manager: "bitwarden", state: "weird", step: "setup", signInUrl: null, errorCode: "plan" },
        ],
      },
    },
  },
  {
    name: "password managers list bad count",
    channel: "password-managers:host-list",
    payload: scoped(null),
    capabilities: ["password-managers-v1"],
    answers: { "/v1/admin/password-managers/list": { managers: [{ ...proton, loginCount: -1 }] } },
  },
  {
    name: "password managers connect key",
    channel: "password-managers:host-connect",
    payload: scoped({ manager: "protonpass", method: { kind: "key", key: "pass-key-1", extra: true } }),
    capabilities: ["password-managers-v1"],
    answers: { "/v1/admin/password-managers/connect": { ...proton, state: "connected", loginCount: 3 } },
  },
  {
    name: "password managers connect unknown manager answer",
    channel: "password-managers:host-connect",
    payload: scoped({ manager: "protonpass", method: { kind: "extra-password", password: "pw" } }),
    capabilities: ["password-managers-v1"],
    answers: { "/v1/admin/password-managers/connect": { ...proton, manager: "lastpass" } },
  },
  {
    name: "password managers connect bad method",
    channel: "password-managers:host-connect",
    payload: scoped({ manager: "protonpass", method: { kind: "magic" } }),
    capabilities: ["password-managers-v1"],
    answers: {},
  },
  {
    name: "password managers cancel",
    channel: "password-managers:host-cancel",
    payload: scoped("protonpass"),
    capabilities: ["password-managers-v1"],
    answers: { "/v1/admin/password-managers/cancel": { ...proton, state: "disconnected" } },
  },
  {
    name: "password managers disconnect",
    channel: "password-managers:host-disconnect",
    payload: scoped("bitwarden"),
    capabilities: ["password-managers-v1"],
    answers: { "/v1/admin/password-managers/disconnect": { ...proton, manager: "bitwarden", state: "failed" } },
  },
  {
    name: "password managers open sign in",
    channel: "password-managers:host-open-sign-in",
    payload: scoped("protonpass"),
    capabilities: ["password-managers-v1"],
    answers: { "/v1/admin/password-managers/list": { managers: [proton] } },
  },
  {
    name: "password managers open sign in not signing in",
    channel: "password-managers:host-open-sign-in",
    payload: scoped("protonpass"),
    capabilities: ["password-managers-v1"],
    answers: { "/v1/admin/password-managers/list": { managers: [{ ...proton, state: "connected" }] } },
  },
  {
    name: "password managers open sign in other host",
    channel: "password-managers:host-open-sign-in",
    payload: scoped("protonpass"),
    capabilities: ["password-managers-v1"],
    answers: {
      "/v1/admin/password-managers/list": { managers: [{ ...proton, signInUrl: "https://evil.test/login" }] },
    },
  },
  {
    name: "password managers open sign in bad manager",
    channel: "password-managers:host-open-sign-in",
    payload: scoped("lastpass"),
    capabilities: ["password-managers-v1"],
    answers: {},
  },
  {
    name: "bitwarden status unsupported",
    channel: "bitwarden-connector:host-status",
    payload: scoped(null),
    capabilities: ["connectors-v1"],
    answers: {},
  },
  {
    name: "bitwarden status",
    channel: "bitwarden-connector:host-status",
    payload: scoped(null),
    capabilities: ["bitwarden-connector-v1"],
    answers: {
      "/v1/admin/connectors/bitwarden/status": {
        state: "connected",
        serverUrl: "https://vault.test",
        error: null,
        x: 1,
      },
    },
  },
  {
    name: "bitwarden connect",
    channel: "bitwarden-connector:host-connect",
    payload: scoped({
      serverUrl: " https://vault.test ",
      clientId: " id ",
      clientSecret: " bw-client-secret-1 ",
      masterPassword: " pw ",
    }),
    capabilities: ["bitwarden-connector-v1"],
    answers: { "/v1/admin/connectors/bitwarden/connect": { state: "connecting", serverUrl: null, error: "slow" } },
  },
  {
    name: "bitwarden connect missing password",
    channel: "bitwarden-connector:host-connect",
    payload: scoped({ serverUrl: "https://vault.test", clientId: "id", clientSecret: "secret" }),
    capabilities: ["bitwarden-connector-v1"],
    answers: {},
  },
  {
    name: "bitwarden disconnect bad answer",
    channel: "bitwarden-connector:host-disconnect",
    payload: scoped(null),
    capabilities: ["bitwarden-connector-v1"],
    answers: { "/v1/admin/connectors/bitwarden/disconnect": { serverUrl: null, error: null } },
  },
  {
    name: "1password status connected",
    channel: "onepassword-connector:host-status",
    payload: scoped(null),
    capabilities: ["onepassword-connector-v1"],
    answers: {
      "/v1/admin/connectors/onepassword/status": {
        state: "connected",
        vaultNames: ["Private"],
        loginCount: 7,
        error: null,
        accounts: [{ id: "x", label: "y" }],
      },
    },
  },
  {
    name: "1password status choose account",
    channel: "onepassword-connector:host-status",
    payload: scoped(null),
    capabilities: ["onepassword-connector-v1"],
    answers: {
      "/v1/admin/connectors/onepassword/status": {
        state: "choose-account",
        vaultNames: ["Private"],
        loginCount: 7,
        error: "pick",
      },
    },
  },
  {
    name: "1password connect with token",
    channel: "onepassword-connector:host-connect-with-token",
    payload: scoped({ token: "  ops_token_1  " }),
    capabilities: ["onepassword-connector-v1"],
    answers: {
      "/v1/admin/connectors/onepassword/connect": {
        state: "connecting",
        vaultNames: [],
        loginCount: null,
        error: null,
      },
    },
  },
  {
    name: "1password disconnect unsupported",
    channel: "onepassword-connector:host-disconnect",
    payload: scoped(null),
    capabilities: [],
    answers: {},
  },
  {
    name: "1password disconnect bad answer",
    channel: "onepassword-connector:host-disconnect",
    payload: scoped(null),
    capabilities: ["onepassword-connector-v1"],
    answers: {
      "/v1/admin/connectors/onepassword/disconnect": {
        state: "disconnected",
        vaultNames: [],
        loginCount: "7",
        error: null,
      },
    },
  },
];

const folder = mkdtempSync(join(tmpdir(), "connector-remote-"));
const records: unknown[] = [];
for (const testCase of CASES) {
  current = testCase;
  calls.length = 0;
  links.length = 0;
  shell.clipboard.length = 0;
  shell.file = null;
  if (typeof testCase.csv === "string") {
    shell.file = join(folder, "logins.csv");
    writeFileSync(shell.file, testCase.csv);
  }
  const handler = handlers.get(testCase.channel);
  if (!handler) throw new Error(`no handler for ${testCase.channel}`);
  let outcome: Record<string, unknown>;
  try {
    const result = await handler(TRUSTED_EVENT, testCase.payload);
    outcome = { result: result === undefined ? null : result };
  } catch (error) {
    outcome = { error: error instanceof Error ? error.message : String(error) };
  }
  records.push({
    ...testCase,
    csv: testCase.csv ?? null,
    outcome,
    calls: [...calls],
    clipboard: [...shell.clipboard],
    links: [...links],
  });
}
rmSync(folder, { recursive: true, force: true });
const out = resolve(import.meta.dir, "../fixtures/remote.cases.json");
writeFileSync(out, `${JSON.stringify(records, null, 2)}\n`);
console.log(`wrote ${records.length} cases to ${out}`);
