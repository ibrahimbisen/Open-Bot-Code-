// biome-ignore-all lint: recorder data, run by hand with bun.
export interface Step {
  op: "load" | "list" | "save" | "delete" | "reveal" | "import" | "importBig" | "reset" | "codes" | "persist" | "write" | "file";
  input?: unknown;
}

export interface Case {
  name: string;
  file?: string;
  persist?: boolean;
  steps: Step[];
}

const AT = 1_700_000_012_345;
const login = (fields: Record<string, unknown>) => ({ kind: "login", id: null, website: "a.test", username: "u", notes: "", password: "pw", ...fields });
const card = (fields: Record<string, unknown>) => ({
  kind: "card",
  id: null,
  label: "",
  nameOnCard: "Ann",
  expMonth: 4,
  expYear: 2031,
  billingContactId: null,
  number: "4111 1111 1111 1111",
  securityCode: "123",
  ...fields,
});
const contact = (fields: Record<string, unknown>) => ({
  kind: "contact",
  id: null,
  label: "",
  fullName: "Ann Lee",
  address: "",
  address2: "",
  city: "",
  region: "",
  postalCode: "",
  country: "",
  phone: "",
  email: "",
  ...fields,
});
const apiKey = (fields: Record<string, unknown>) => ({ kind: "apiKey", id: null, name: "OPENAI_API_KEY", notes: "", key: "sk-1", ...fields });
const envelope = (record: unknown) =>
  `${JSON.stringify({ version: 1, record: Buffer.concat([Buffer.from("enc:"), Buffer.from(JSON.stringify(record), "utf8").reverse()]).toString("base64") })}\n`;

export const CASES: Case[] = [
  { name: "an empty vault", steps: [{ op: "load" }, { op: "list" }, { op: "codes", input: AT }, { op: "file" }] },
  {
    name: "every kind is saved, listed, revealed and written",
    steps: [
      { op: "load" },
      { op: "save", input: contact({ label: " Home ", country: "us", email: "a@b.test", agents: ["agent-1", "agent-1", "agent-2"] }) },
      { op: "save", input: card({ billingContactId: "$id0", fillSites: ["https://shop.test"], label: "Visa" }) },
      { op: "save", input: login({ website: " https://www.a.test/login ", twoStepKey: "otpauth://totp/A:u?secret=jbswy3dpehpk3pxp&digits=8&period=60&algorithm=sha256", notes: " n " }) },
      { op: "save", input: apiKey({ notes: "main" }) },
      { op: "save", input: card({ number: "5555-5555-5555-4444", securityCode: "", expMonth: 12, expYear: 2099 }) },
      { op: "save", input: card({ number: "378282246310005", securityCode: "1234" }) },
      { op: "save", input: card({ number: "6011111111111117", securityCode: null }) },
      { op: "save", input: login({ website: "http://b.test:8080", twoStepKey: " JBSW Y3DP EHPK 3PXP " }) },
      { op: "reveal", input: { id: "$id2", field: "password" } },
      { op: "reveal", input: { id: "$id1", field: "number" } },
      { op: "reveal", input: { id: "$id1", field: "securityCode" } },
      { op: "reveal", input: { id: "$id3", field: "key" } },
      { op: "reveal", input: { id: "$id3", field: "password" } },
      { op: "reveal", input: { id: "$id1", field: "key" } },
      { op: "codes", input: AT },
      { op: "codes", input: 59_000 },
      { op: "list" },
      { op: "file" },
    ],
  },
  {
    name: "edits keep secrets and scope",
    steps: [
      { op: "save", input: login({ agents: ["x"] }) },
      { op: "save", input: login({ id: "$id0", password: null, username: "v", notes: "kept" }) },
      { op: "save", input: login({ id: "$id0", password: null, twoStepKey: "JBSWY3DPEHPK3PXP", agents: null }) },
      { op: "save", input: login({ id: "$id0", password: null, twoStepKey: "" }) },
      { op: "save", input: card({ fillSites: [] }) },
      { op: "save", input: card({ id: "$id1", number: null, securityCode: null, label: "Edited" }) },
      { op: "save", input: apiKey({}) },
      { op: "save", input: apiKey({ id: "$id2", key: null, notes: "new" }) },
      { op: "save", input: contact({}) },
      { op: "save", input: contact({ id: "$id3", fullName: "", phone: "+1 555", agents: ["a"] }) },
      { op: "save", input: login({ id: "missing" }) },
      { op: "save", input: card({ id: "missing" }) },
      { op: "save", input: card({ billingContactId: "missing" }) },
      { op: "reveal", input: { id: "$id0", field: "password" } },
      { op: "reveal", input: { id: "$id1", field: "securityCode" } },
      { op: "file" },
    ],
  },
  {
    name: "a new login with a known site and user name updates the saved ones",
    steps: [
      { op: "save", input: login({ website: "https://a.test", agents: ["one"] }) },
      { op: "save", input: login({ website: "https://www.a.test/other", password: "p2", agents: ["two"] }) },
      { op: "save", input: login({ website: "a.test", notes: "note", password: "p3" }) },
      { op: "save", input: login({ website: "http://a.test", password: "p4" }) },
      { op: "save", input: login({ website: "https://a.test", username: "other", password: "p5" }) },
      { op: "list" },
      { op: "reveal", input: { id: "$id0", field: "password" } },
      { op: "file" },
    ],
  },
  {
    name: "inputs are refused like the TypeScript decoders",
    steps: [
      { op: "save", input: null },
      { op: "save", input: [] },
      { op: "save", input: { kind: "login" } },
      { op: "save", input: { kind: "other", id: null } },
      { op: "save", input: { kind: "login", id: "" } },
      { op: "save", input: { kind: "login", id: "x".repeat(65) } },
      { op: "save", input: login({ website: 1 }) },
      { op: "save", input: login({ website: "ftp://a.test" }) },
      { op: "save", input: login({ website: "https://user:pw@a.test" }) },
      { op: "save", input: login({ website: "x".repeat(513) }) },
      { op: "save", input: login({ password: "  " }) },
      { op: "save", input: login({ password: "p".repeat(1025) }) },
      { op: "save", input: login({ password: null }) },
      { op: "save", input: login({ twoStepKey: "short" }) },
      { op: "save", input: login({ twoStepKey: 5 }) },
      { op: "save", input: login({ username: null }) },
      { op: "save", input: login({ notes: "n".repeat(4097) }) },
      { op: "save", input: login({ agents: [] }) },
      { op: "save", input: login({ agents: [""] }) },
      { op: "save", input: login({ agents: "a" }) },
      { op: "save", input: login({ agents: [1] }) },
      { op: "save", input: login({ agents: ["a".repeat(129)] }) },
      { op: "save", input: card({ number: "4111 1111 1111 1112" }) },
      { op: "save", input: card({ number: "4111" }) },
      { op: "save", input: card({ number: "x".repeat(33) }) },
      { op: "save", input: card({ number: null }) },
      { op: "save", input: card({ securityCode: "12a" }) },
      { op: "save", input: card({ expMonth: 13 }) },
      { op: "save", input: card({ expYear: 1999 }) },
      { op: "save", input: card({ expMonth: 2.5 }) },
      { op: "save", input: card({ expYear: "2030" }) },
      { op: "save", input: card({ billingContactId: "" }) },
      { op: "save", input: card({ fillSites: "x" }) },
      { op: "save", input: card({ fillSites: [1] }) },
      { op: "save", input: card({ fillSites: Array.from({ length: 101 }, () => "a") }) },
      { op: "save", input: card({ label: 7 }) },
      { op: "save", input: contact({ fullName: "" }) },
      { op: "save", input: contact({ country: "usa" }) },
      { op: "save", input: contact({ city: null }) },
      { op: "save", input: apiKey({ name: "lower" }) },
      { op: "save", input: apiKey({ name: " SPACED_KEY " }) },
      { op: "save", input: apiKey({ key: "" }) },
      { op: "save", input: apiKey({ key: null }) },
      { op: "save", input: apiKey({ key: "k".repeat(8193) }) },
      { op: "delete", input: "" },
      { op: "delete", input: 3 },
      { op: "delete", input: "x".repeat(65) },
      { op: "delete", input: "nope" },
      { op: "reveal", input: null },
      { op: "reveal", input: { id: null, field: "password" } },
      { op: "reveal", input: { id: "a", field: "twoStepKey" } },
      { op: "reveal", input: { id: "a", field: "password" } },
      { op: "list" },
    ],
  },
  {
    name: "API key names are unique for each reader",
    steps: [
      { op: "save", input: apiKey({}) },
      { op: "save", input: apiKey({ key: "sk-2" }) },
      { op: "save", input: apiKey({ key: "sk-3", agents: ["a"] }) },
      { op: "save", input: apiKey({ key: "sk-4", agents: ["b", "a"] }) },
      { op: "save", input: apiKey({ key: "sk-5", agents: ["b"] }) },
      { op: "save", input: apiKey({ id: "$id1", key: null, agents: null }) },
      { op: "list" },
    ],
  },
  {
    name: "deleting an item clears it from cards",
    steps: [
      { op: "save", input: contact({}) },
      { op: "save", input: card({ billingContactId: "$id0" }) },
      { op: "delete", input: "$id0" },
      { op: "delete", input: "$id0" },
      { op: "delete", input: "$id1" },
      { op: "list" },
      { op: "file" },
    ],
  },
  {
    name: "a CSV import adds, merges and skips rows",
    steps: [
      { op: "save", input: login({ website: "https://dup.test", username: "u", password: "same" }) },
      {
        op: "import",
        input:
          "﻿name,url,username,password,notes,totp,type\r\n" +
          "Dup,https://dup.test/x,u,same,,JBSWY3DPEHPK3PXP,login\r\n" +
          "Dup again,https://dup.test,u,same,,,\r\n" +
          "New,new.test,new,pw,\" multi\nline \",otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=45,\r\n" +
          "Note,,,,,,note\r\n" +
          "Card,,,,,,card\r\n" +
          "NoPass,nopass.test,u,  ,,,\r\n" +
          "BadSite,ftp://bad.test,u,p,,,\r\n" +
          "BadKey,key.test,u,p,,notakey,\r\n" +
          "Long,long.test,u," +
          "p".repeat(1025) +
          ",,,\r\n" +
          ",,,,,,\r\n",
      },
      { op: "import", input: "url,password\nnew.test,pw\n" },
      { op: "import", input: "url,password\nnew.test,pw\n" },
      { op: "import", input: "username,password\nu,p\n" },
      { op: "import", input: "" },
      { op: "import", input: "url,password\n\"open" },
      { op: "import", input: "login_uri,login_password,login_username,email,Login_TOTP\nhttps://e.test,p,,mail@e.test,\n" },
      { op: "list" },
      { op: "codes", input: AT },
      { op: "file" },
    ],
  },
  { name: "a full vault refuses a change", steps: [{ op: "importBig", input: { rows: 820, notes: 4096 } }, { op: "list" }, { op: "file" }] },
  {
    name: "an unreadable file closes the vault until it is reset",
    file: "not json",
    steps: [
      { op: "load" },
      { op: "list" },
      { op: "save", input: login({}) },
      { op: "delete", input: "x" },
      { op: "reveal", input: { id: "x", field: "password" } },
      { op: "import", input: "url,password\na.test,p\n" },
      { op: "import", input: "" },
      { op: "codes", input: AT },
      { op: "write", input: "still not json" },
      { op: "list" },
      { op: "reset" },
      { op: "file" },
      { op: "save", input: login({}) },
      { op: "list" },
    ],
  },
  {
    name: "a file that becomes readable opens on the next list",
    file: "{}",
    steps: [{ op: "load" }, { op: "write", input: envelope({ logins: [], cards: [], contacts: [] }) }, { op: "list" }, { op: "list" }],
  },
  {
    name: "no secret storage closes the vault",
    persist: false,
    steps: [
      { op: "load" },
      { op: "list" },
      { op: "save", input: login({}) },
      { op: "reveal", input: { id: "x", field: "password" } },
      { op: "codes", input: AT },
      { op: "reset" },
      { op: "persist", input: true },
      { op: "list" },
      { op: "save", input: login({}) },
      { op: "persist", input: false },
      { op: "reset" },
      { op: "list" },
      { op: "persist", input: true },
      { op: "reset" },
      { op: "file" },
    ],
  },
  { name: "a newer envelope version is unreadable", file: JSON.stringify({ version: 2, record: "" }), steps: [{ op: "load" }, { op: "list" }] },
  { name: "a record the cipher cannot open is unreadable", file: JSON.stringify({ version: 1, record: "bm9wZQ==" }), steps: [{ op: "load" }] },
  { name: "a record with a bad item is unreadable", file: envelope({ logins: [{ id: "a" }], cards: [], contacts: [] }), steps: [{ op: "load" }] },
  { name: "a null optional key is unreadable", file: envelope({ logins: [{ id: "a", website: "w", username: "u", password: "p", notes: "", twoStepKey: null }], cards: [], contacts: [] }), steps: [{ op: "load" }] },
  { name: "a record without contacts is unreadable", file: envelope({ logins: [], cards: [] }), steps: [{ op: "load" }] },
  {
    name: "an older record without API keys and with extra keys opens",
    file: envelope({
      logins: [{ id: "l1", website: "https://old.test", username: "u", password: "p", notes: "", extra: true, twoStepKey: "JBSWY3DPEHPK3PXP" }],
      cards: [{ id: "c1", label: "", nameOnCard: "", number: "4111111111111111", expMonth: 1.5, expYear: 2030, securityCode: "", billingContactId: null, fillSites: [{ page: "p", frames: ["f"] }] }],
      contacts: [],
      unknown: 1,
    }),
    steps: [
      { op: "load" },
      { op: "list" },
      { op: "codes", input: AT },
      { op: "save", input: card({ id: "c1", number: null, securityCode: null, fillSites: ["p"] }) },
      { op: "file" },
      { op: "save", input: card({ id: "c1", number: null, securityCode: null, fillSites: ["q"] }) },
      { op: "file" },
    ],
  },
];
