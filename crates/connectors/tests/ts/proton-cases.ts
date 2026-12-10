// biome-ignore-all lint: recorder cases, run by hand with bun.
export interface Answer {
  code: number | null;
  stdout?: string;
  stderr?: string;
  chunks?: string[];
  hold?: boolean;
}

export type Step =
  | { op: "load" }
  | { op: "list" }
  | { op: "connect"; input: unknown }
  | { op: "cancel"; manager: string }
  | { op: "disconnect"; manager: string }
  | { op: "signInPage"; manager: string }
  | { op: "release"; key: string }
  | { op: "file" }
  | { op: "dataExists" };

export interface Case {
  name: string;
  file?: unknown;
  installer?: boolean;
  script: Record<string, Answer[]>;
  steps: Step[];
}

const vaults = JSON.stringify({
  vaults: [
    { name: "Personal", share_id: "s1" },
    { name: "Shared with CodeBot", share_id: "s2" },
  ],
});

const items = (share: string, ids: string[]) =>
  JSON.stringify({
    items: ids.map((id, index) => ({ id, share_id: share, state: 1, modify_time: 100 + index, title: `Login ${id}` })),
  });

const view = (user: string, url: string, totp = false) =>
  JSON.stringify({
    item: { content: { content: { Login: { username: user, urls: [url], password: "pw", totp_uri: totp ? "otpauth://x" : "" } } } },
  });

const indexScript = {
  "vault list --output json": [{ code: 0, stdout: vaults }, { code: 0, stdout: vaults }],
  "item list --share-id s1 --filter-type login --output json": [{ code: 0, stdout: items("s1", ["i1"]) }],
  "item list --share-id s2 --filter-type login --output json": [{ code: 0, stdout: items("s2", ["i2", "i3"]) }],
  "item view pass://s1/i1 --output json": [{ code: 0, stdout: view("me", "https://example.com", true) }],
  "item view pass://s2/i2 --output json": [{ code: 0, stdout: view("you", "example.org") }],
  "item view pass://s2/i3 --output json": [
    { code: 0, stdout: JSON.stringify({ item: { content: { email: "e@x.test", urls: "bad", totp: "123" } } }) },
  ],
};

const key = { manager: "protonpass", method: { kind: "key", key: "  PROTON_PASS_PERSONAL_ACCESS_TOKEN=pst_abc::def  " } };

export const CASES: Case[] = [
  {
    name: "list and refusals",
    script: {},
    steps: [
      { op: "load" },
      { op: "list" },
      { op: "connect", input: { manager: "bitwarden", method: { kind: "browser" } } },
      { op: "cancel", manager: "onepassword" },
      { op: "disconnect", manager: "bitwarden" },
      { op: "connect", input: { manager: "protonpass", method: { kind: "extra-password", password: "x" } } },
      { op: "cancel", manager: "protonpass" },
      { op: "signInPage", manager: "protonpass" },
      { op: "signInPage", manager: "onepassword" },
    ],
  },
  {
    name: "invalid key",
    script: {},
    steps: [{ op: "connect", input: { manager: "protonpass", method: { kind: "key", key: "abc" } } }, { op: "list" }],
  },
  {
    name: "key connect then index then disconnect",
    script: {
      login: [{ code: 0 }],
      ...indexScript,
    },
    steps: [
      { op: "connect", input: key },
      { op: "list" },
      { op: "file" },
      { op: "dataExists" },
      { op: "disconnect", manager: "protonpass" },
      { op: "list" },
      { op: "file" },
      { op: "dataExists" },
    ],
  },
  {
    name: "key connect with a vault list that fails",
    script: {
      login: [{ code: 0 }],
      "vault list --output json": [{ code: 2, stderr: "invalid or expired personal access token" }],
    },
    steps: [{ op: "connect", input: key }, { op: "list" }, { op: "file" }],
  },
  {
    name: "plan missing",
    script: { login: [{ code: 1, stdout: "This user is not yet allowed to use our CLI" }] },
    steps: [{ op: "connect", input: key }, { op: "list" }],
  },
  {
    name: "no installer",
    installer: false,
    script: {},
    steps: [{ op: "connect", input: key }, { op: "list" }],
  },
  {
    name: "index read expires the access",
    script: {
      login: [{ code: 0 }, { code: 0 }, { code: 1, stderr: "Token invalid, expired or has been deleted" }],
      "vault list --output json": [{ code: 0, stdout: vaults }, { code: 3, stderr: "session gone" }],
    },
    steps: [{ op: "connect", input: key }, { op: "list" }, { op: "connect", input: key }, { op: "list" }],
  },
  {
    name: "browser sign in",
    script: {
      login: [
        {
          code: 0,
          chunks: ["Open http://evil.test/x and ", "https://account.proton.me/authorize?code=1 in a browser\n"],
          hold: true,
        },
        { code: 0 },
      ],
      "vault list --output json": [
        { code: 0, stdout: JSON.stringify([{ title: "Personal", share_id: "s1" }]) },
        { code: 0, stdout: vaults },
        { code: 0, stdout: vaults },
      ],
      "vault create --name Shared with CodeBot": [{ code: 0 }],
      "agent create $agent --expiration 1y --vault Shared with CodeBot": [
        { code: 0, stdout: JSON.stringify({ token: "pst_new::secret" }) },
      ],
      logout: [{ code: 1 }],
      "logout --force": [{ code: 0 }],
      "item list --share-id s1 --filter-type login --output json": [{ code: 0, stdout: items("s1", []) }],
      "item list --share-id s2 --filter-type login --output json": [{ code: 0, stdout: items("s2", []) }],
    },
    steps: [
      { op: "connect", input: { manager: "protonpass", method: { kind: "browser" } } },
      { op: "signInPage", manager: "protonpass" },
      { op: "list" },
      { op: "release", key: "login" },
      { op: "list" },
      { op: "file" },
    ],
  },
  {
    name: "browser sign in times out",
    script: { login: [{ code: null }], logout: [{ code: 0 }] },
    steps: [{ op: "connect", input: { manager: "protonpass", method: { kind: "browser" } } }, { op: "list" }],
  },
  {
    name: "browser sign in without the shared vault fails",
    script: {
      login: [{ code: 0 }],
      "vault list --output json": [{ code: 0, stdout: "[]" }],
      "vault create --name Shared with CodeBot": [{ code: 1 }],
      logout: [{ code: 0 }],
    },
    steps: [{ op: "connect", input: { manager: "protonpass", method: { kind: "browser" } } }, { op: "list" }],
  },
  {
    name: "cancel a browser sign in",
    script: {
      login: [{ code: 0, chunks: ["https://account.proton.me/login\n"], hold: true }],
      logout: [{ code: 0 }],
    },
    steps: [
      { op: "connect", input: { manager: "protonpass", method: { kind: "browser" } } },
      { op: "cancel", manager: "protonpass" },
      { op: "list" },
      { op: "signInPage", manager: "protonpass" },
    ],
  },
  {
    name: "load an expired record",
    file: {
      token: "pst_old::key",
      encryptionKey: "k".repeat(64),
      agentName: "CodeBot old 000000",
      vaultNames: ["Personal", "Shared with CodeBot"],
      method: "browser",
      expiresAt: 1_600_000_000_000,
      connectedAt: 1_500_000_000_000,
    },
    script: {},
    steps: [{ op: "load" }, { op: "list" }, { op: "disconnect", manager: "protonpass" }, { op: "list" }, { op: "file" }],
  },
  {
    name: "load a record",
    file: {
      token: "pst_old::key",
      encryptionKey: "k".repeat(64),
      agentName: null,
      vaultNames: ["Shared with CodeBot", "Personal"],
      method: "key",
      expiresAt: null,
      connectedAt: 1_500_000_000_000,
    },
    script: { login: [{ code: 1, stderr: "Already authenticated" }], ...indexScript },
    steps: [{ op: "load" }, { op: "list" }],
  },
  {
    name: "index with a damaged item",
    script: {
      login: [{ code: 0 }],
      "vault list --output json": [{ code: 0, stdout: vaults }, { code: 0, stdout: vaults }],
      "item list --share-id s1 --filter-type login --output json": [{ code: 0, stdout: items("s1", ["i1"]) }],
      "item list --share-id s2 --filter-type login --output json": [{ code: 0, stdout: JSON.stringify({ items: [{ id: 4 }] }) }],
    },
    steps: [{ op: "connect", input: key }, { op: "list" }],
  },
  {
    name: "load a damaged record",
    file: "not a record",
    script: {},
    steps: [{ op: "load" }, { op: "list" }],
  },
];
