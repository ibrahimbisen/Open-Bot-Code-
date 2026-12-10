// biome-ignore-all lint: fixture recorder, run by hand with bun.
// Records the vault routes of the TypeScript Team API server (`route-vault.ts`, `route-vault-import.ts`): a real
// `TeamApiServer` on a loopback port with a real `TeamStore` and a real `VaultService` (a test cipher, no key store),
// as `record-team-api.ts` drives the base routes. Writes `tests/fixtures/team-api-vault.json`; the core test
// `crates/core/tests/team_api_vault.rs` replays it against the Rust server with the Rust `VaultService` (the same
// test cipher). Owner SRV3. Run (the data goes under `$OBC/data/srv3/`, removed at the end):
//   $OBC/tools/heavy.sh ~/.bun/bin/bun crates/host/tools/record-team-api-vault.ts
// Setup: `team-api-recorder.ts`. Placeholders in requests: `<token>`, `<memberToken>`, `<invite>` and the vault item ids
// `<login>`, `<card>`, `<apiKey>` (from the answers that made them). In answers: the same, plus UUIDs (`<uuid>`), ISO
// times (`<time>`), session tokens, and the two-step codes (`<code>`, `<remainingMs>`).

const { record, owner, member, post, SIGN_IN, values, userData, runCauseEffect } = await import("./team-api-recorder");
const { join } = await import("node:path");
const { VaultService } = await import("../../../src/main/vault-service");
const { VaultStore } = await import("../../../src/main/vault-store");

// The test cipher of `crates/connectors/tests/ts/record-vault.ts` (the Rust replay uses the same one).
const cipher = {
  canPersist: () => true,
  encrypt: (value: string) => Buffer.concat([Buffer.from("enc:"), Buffer.from(value, "utf8").reverse()]),
  decrypt: (value: Buffer) => {
    if (!value.subarray(0, 4).equals(Buffer.from("enc:"))) throw new Error("Cannot decrypt.");
    return Buffer.from(value.subarray(4)).reverse().toString("utf8");
  },
};
const vault = new VaultService({
  store: new VaultStore(join(userData, "codebot-vault-v1.json"), cipher),
  canPersist: cipher.canPersist,
});
await runCauseEffect(vault.load());

const ALL = "vault-v1,vault-v2,vault-v3,vault-v4,vault-import-v1";
const OWNER_AUTH = owner(ALL);
const OWNER_NO_CAPS = owner();
const OWNER_V1 = owner("vault-v1");
const MEMBER_AUTH = member(ALL);
const ask = (name: string, target: string, body: unknown, headers: Record<string, string> = OWNER_AUTH) =>
  post(name, target, body, headers);
const login = {
  kind: "login",
  id: null,
  website: "https://www.a.test/login",
  username: "ann",
  notes: "n",
  password: "pw-1",
  twoStepKey: "JBSW Y3DP EHPK 3PXP",
};
const card = {
  kind: "card",
  id: null,
  label: "Visa",
  nameOnCard: "Ann",
  expMonth: 4,
  expYear: 2031,
  billingContactId: null,
  number: "4111 1111 1111 1111",
  securityCode: "123",
};
const apiKey = { kind: "apiKey", id: null, name: "OPENAI_API_KEY", notes: "", key: "sk-1" };
const V = "/v1/admin/vault";
const entries = [
  ...SIGN_IN,
  ask("list without the capability", `${V}/list`, {}, OWNER_NO_CAPS),
  ask("v2 list with only vault-v1", `${V}/v2/list`, {}, OWNER_V1),
  ask("list as a member", `${V}/list`, {}, MEMBER_AUTH),
  ask("list with bad JSON", `${V}/list`, "{not json"),
  { name: "GET of the list route", method: "GET", target: `${V}/list`, headers: OWNER_AUTH },
  ask("empty list", `${V}/list`, {}),
  ask("v4 empty list", `${V}/v4/list`, {}),
  ask("save a login", `${V}/v4/save`, login),
  ask("save a card", `${V}/v2/save`, card),
  ask("save an API key", `${V}/v2/save`, apiKey),
  ask("save an API key over v1", `${V}/save`, apiKey),
  ask("save without a kind", `${V}/v4/save`, { id: null, website: "a.test" }),
  ask("save a login without a password", `${V}/v4/save`, { ...login, password: "" }),
  ask("save a login with agents", `${V}/v4/save`, { ...login, website: "b.test", agents: ["agent-1"] }),
  ask("v1 list", `${V}/list`, {}),
  ask("v2 list", `${V}/v2/list`, {}),
  ask("v3 list", `${V}/v3/list`, {}),
  ask("v4 list", `${V}/v4/list`, {}),
  ask("reveal the password", `${V}/reveal`, { id: "<login>", field: "password" }),
  ask("reveal the card number", `${V}/v4/reveal`, { id: "<card>", field: "number" }),
  ask("reveal the key over v2", `${V}/v2/reveal`, { id: "<apiKey>", field: "key" }),
  ask("reveal a bad field", `${V}/reveal`, { id: "<login>", field: "pin" }),
  ask("reveal a missing item", `${V}/reveal`, { id: "missing", field: "password" }),
  ask("v3 codes", `${V}/v3/codes`, {}),
  ask("v4 codes", `${V}/v4/codes`, {}),
  ask("v1 codes", `${V}/codes`, {}),
  ask("reset a readable vault", `${V}/reset`, {}),
  ask("v1 delete of an API key", `${V}/delete`, { id: "<apiKey>" }),
  ask("delete without an id", `${V}/v2/delete`, {}),
  ask("delete a missing item", `${V}/v2/delete`, { id: "missing" }),
  ask("delete an id over the limit", `${V}/v2/delete`, { id: "x".repeat(65) }),
  ask("v2 delete of the API key", `${V}/v2/delete`, { id: "<apiKey>" }),
  ask("import without the capability", `${V}/import`, { csv: "" }, OWNER_V1),
  ask("import as a member", `${V}/import`, { csv: "" }, MEMBER_AUTH),
  ask("import without csv", `${V}/import`, {}),
  ask("import a bad csv", `${V}/import`, { csv: "nothing,here\n" }),
  ask("import logins", `${V}/import`, {
    csv: "name,url,username,password\nA,https://a.test,ann,pw-1\nB,https://c.test,bob,pw-2\n,,,\n",
  }),
  ask("v4 list after the import", `${V}/v4/list`, {}),
];

/** The id of the item of `kind` an answer's state lists (the first one not named yet). */
function itemId(body: string, kind: string): string | undefined {
  const items = (JSON.parse(body) as { items?: { id: string; kind: string }[] }).items ?? [];
  const known = new Set(values.values());
  return items.find((item) => item.kind === kind && !known.has(item.id))?.id;
}

await record("team-api-vault.json", { vault }, entries, (entry, body) => {
  for (const [name, kind, placeholder] of [
    ["save a login", "login", "<login>"],
    ["save a card", "card", "<card>"],
    ["save an API key", "apiKey", "<apiKey>"],
  ] as const) {
    const id = entry.name === name ? itemId(body, kind) : undefined;
    if (id) values.set(placeholder, id);
  }
});
