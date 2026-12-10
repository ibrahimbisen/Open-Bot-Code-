// @vitest-environment node
// Recorded fixtures of the CRM app channels for the Rust port (crates/app-catalog, `crm`).
//
// Each scenario runs the real `crmIpcHandlers` (through the trusted IPC layer, as Electron registers them) on the real
// CRM, a `CodeBotDatabase` in a temporary folder, the CRM preference store and the Stripe key store (with the cipher
// of `codebot_services::FakeCipher`), and the real Stripe adapter on a fake `fetch`. The ids come from a counter and
// the clock is fixed, so the Rust replay (`cargo test -p codebot-app-catalog --test crm_parity`) must give the same
// results, errors with their references, `crm-changed` events, Stripe requests and files.
//
// This test re-runs the scenarios and checks them against the fixture files.
// Regenerate the fixtures: CRM_WRITE_FIXTURES=1 bunx vitest run src/main/rust-bridge/app-catalog-crm.test.ts
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { IPC_ENDPOINTS } from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { createCrm } from "../../backend/crm/crm";
import { CrmError } from "../../backend/crm/crm-handle";
import { stripeSource } from "../../backend/crm/crm-stripe";
import { runCauseEffect } from "../../backend/effect-boundary";
import { createCrmPreferenceStore, crmSettingsStore } from "../crm-preference-store";
import { crmIpcHandlers } from "../ipc/crm-handlers";
import { RemoteProtocolError } from "../remote-server-errors";
import { RemoteWorkflowError } from "../remote-service-effects";
import { VoiceApiKeyStore } from "../voice-api-key-store";

const { ids, registrations } = vi.hoisted(() => ({
  ids: { next: 0 },
  registrations: new Map<string, (event: unknown, payload?: unknown) => unknown>(),
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle(channel: string, listener: (event: unknown, payload?: unknown) => unknown) {
      registrations.set(channel, listener);
    },
  },
}));

// `newCrmId()` (crm-store.ts): a counter, as the Rust replay's id source gives it.
vi.mock("node:crypto", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:crypto")>();
  const randomBytes = (size: number) => {
    if (size === 16 && new Error().stack?.includes("crm-store")) {
      ids.next += 1;
      return Buffer.from(ids.next.toString(16).padStart(32, "0"), "hex");
    }
    return actual.randomBytes(size);
  };
  return { ...actual, default: { ...actual, randomBytes }, randomBytes };
});

const fixtureDir = resolve(dirname(fileURLToPath(import.meta.url)), "../../../crates/app-catalog/tests/fixtures/crm");
const MAIN_FRAME = { url: "codebot-app://app/index.html" };
const STRIPE_BASE = "https://stripe.test";
const SETTINGS_FILE = "codebot-crm-v1.json";
const KEY_FILE = "crm-stripe-key.json";

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type StripeAnswer = { status: number; body: Json };
type StripeAnswers = Record<string, StripeAnswer | null>;
type Outcome = { result: Json } | { error: { message: string; reference: string | null } };

interface Step {
  method: string;
  params: Json;
  /** The `crm-changed` events to wait for after the call, the event of the background Stripe sync's end included. */
  wait: number;
  /** Changes to the fake Stripe answers before the call (`null` removes an answer: Stripe answers 404). */
  stripe: StripeAnswers;
  outcome: Outcome;
  events: number;
}

interface Fixture {
  format: 1;
  name: string;
  /** The fixed time of the CRM and of the Stripe adapter. */
  clock: string;
  steps: Step[];
  /** The Stripe requests: `GET <path and query> <Authorization> <Stripe-Version>`, in order. */
  requests: string[];
  /** The CRM files at the end (`null`: no file). */
  files: Record<string, string | null>;
}

type Run = (method: string, params: Json, options?: { wait?: number; stripe?: StripeAnswers }) => Promise<Outcome>;

const sealed = (value: string) => Buffer.concat([Buffer.from("enc:"), Buffer.from(value).reverse()]);
const fakeCipher = {
  canPersist: () => true,
  encrypt: sealed,
  decrypt: (value: Buffer) => {
    if (!value.subarray(0, 4).equals(Buffer.from("enc:"))) throw new Error("Cannot decrypt.");
    return Buffer.from(value.subarray(4)).reverse().toString();
  },
};

function referenceOf(error: unknown): string | null {
  const name = error instanceof Error ? error.name : "";
  return /^Error\[ref:(.+)\]$/u.exec(name)?.[1] ?? null;
}

function plain(value: unknown): Json {
  if (value === undefined) return null;
  const parsed: Json = JSON.parse(JSON.stringify(value));
  return parsed;
}

async function until(check: () => boolean, label: string): Promise<void> {
  const deadline = Date.now() + 10_000;
  while (!check()) {
    if (Date.now() > deadline) throw new Error(`Timed out waiting for ${label}.`);
    await new Promise((done) => setTimeout(done, 5));
  }
}

async function record(name: string, clock: string, script: (run: Run) => Promise<void>): Promise<Fixture> {
  const folder = mkdtempSync(join(tmpdir(), "crm-fixture-"));
  ids.next = 0;
  registrations.clear();
  const now = () => new Date(clock);
  const answers: Record<string, StripeAnswer> = {};
  const requests: string[] = [];
  let events = 0;
  const database = new CodeBotDatabase(folder);
  await runCauseEffect(database.initialize());
  const preference = createCrmPreferenceStore(join(folder, SETTINGS_FILE));
  await Effect.runPromise(preference.load());
  const keyStore = new VoiceApiKeyStore({ path: join(folder, KEY_FILE), cipher: fakeCipher });
  await Effect.runPromise(keyStore.load());
  const crm = await Effect.runPromise(
    createCrm({
      database,
      changed: () => {
        events += 1;
      },
      now,
      settings: crmSettingsStore(preference),
      sources: {
        keys: {
          get: () => keyStore.get(),
          set: (_kind, key) =>
            keyStore.set(key).pipe(
              Effect.mapError(
                (failure) =>
                  new CrmError({
                    code: "refused",
                    message:
                      failure.cause instanceof Error &&
                      failure.cause.message === sourceText("error.app.secretStorageUnavailable")
                        ? failure.cause.message
                        : sourceText("error.crm.sourceKeySaveFailed"),
                  }),
              ),
            ),
        },
        adapters: [
          stripeSource({
            now,
            apiBase: STRIPE_BASE,
            fetch: async (input, init) => {
              const target = `${input.pathname}${input.search}`;
              const headers = new Headers(init.headers);
              requests.push(`GET ${target} ${headers.get("authorization")} ${headers.get("stripe-version")}`);
              const answer = answers[target];
              if (!answer) return new Response("{}", { status: 404 });
              const body = typeof answer.body === "string" ? answer.body : JSON.stringify(answer.body);
              return new Response(body, { status: answer.status });
            },
          }),
        ],
      },
    }),
  );
  // A remote server with the CRM: the answer of each route, decoded as `RemoteServerClient.request` decodes it (a
  // refused answer is `RemoteProtocolError("protocol_error", error.remote.unsafeData)`).
  const remoteServers = {
    supportsCapability: (serverId: string) => serverId === "crm-server",
    request: <T>(_serverId: string, path: string, decoder: (value: unknown) => T) =>
      Effect.try({
        try: () => decoder(remoteAnswers[path]),
        catch: () =>
          new RemoteWorkflowError({
            cause: new RemoteProtocolError("protocol_error", sourceText("error.remote.unsafeData")),
          }),
      }),
  };
  const { crm: group } = crmIpcHandlers({ crm, remoteServers });
  const channels = new Map(Object.entries(IPC_ENDPOINTS.crm).map(([key, endpoint]) => [key, endpoint.channel]));
  for (const [key, bind] of Object.entries(group)) bind(channels.get(key) ?? key);
  const steps: Step[] = [];
  const run: Run = async (method, params, options = {}) => {
    const stripe = options.stripe ?? {};
    for (const [target, answer] of Object.entries(stripe)) {
      if (answer === null) delete answers[target];
      else answers[target] = answer;
    }
    const listener = registrations.get(method);
    if (!listener) throw new Error(`No listener on ${method}.`);
    const before = events;
    let outcome: Outcome;
    try {
      outcome = { result: plain(await listener({ senderFrame: MAIN_FRAME, sender: { id: 1 } }, params)) };
    } catch (error) {
      outcome = {
        error: { message: error instanceof Error ? error.message : String(error), reference: referenceOf(error) },
      };
    }
    const wait = options.wait ?? 0;
    if (wait > 0) await until(() => events >= before + wait, `${wait} CRM events after ${method}`);
    // A call that sends its event later than its answer (none today) would show here as a changed count.
    await new Promise((done) => setTimeout(done, 0));
    steps.push({ method, params, wait, stripe, outcome, events: events - before });
    return outcome;
  };
  try {
    await script(run);
  } finally {
    await Effect.runPromise(crm.close());
    database.close();
  }
  const fileText = (file: string) => {
    try {
      return readFileSync(join(folder, file), "utf8");
    } catch {
      return null;
    }
  };
  const files = { [SETTINGS_FILE]: fileText(SETTINGS_FILE), [KEY_FILE]: fileText(KEY_FILE) };
  rmSync(folder, { recursive: true, force: true });
  return { format: 1, name, clock, steps, requests, files };
}

const local = (payload?: Json): Json =>
  payload === undefined ? { serverId: "local" } : { serverId: "local", payload };
const idOf = (outcome: Outcome): string => {
  if (!("result" in outcome)) throw new Error(`The step failed: ${JSON.stringify(outcome)}`);
  const id = recordOf(outcome.result).id;
  if (typeof id !== "string") throw new Error(`No id: ${JSON.stringify(outcome)}`);
  return id;
};
const resultOf = (outcome: Outcome): Record<string, Json> => {
  if (!("result" in outcome)) throw new Error(`The step failed: ${JSON.stringify(outcome)}`);
  return recordOf(outcome.result);
};

/** The fields of an object answer (none for any other answer). */
function recordOf(value: Json | undefined): { [key: string]: Json } {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value : {};
}

/** The `id` of each object in a list answer. */
function idsOf(value: Json | undefined): string[] {
  if (!Array.isArray(value)) return [];
  return value.map((item) => recordOf(item).id).filter((id): id is string => typeof id === "string");
}

/** The answers of the fake remote server (`crm-server`), by route. */
const remoteAnswers: { [route: string]: Json } = {
  "/v1/crm/overview": { statuses: [], tags: [], privateFields: [], agentIds: [], proposals: [], sources: [] },
  "/v1/crm/settings": { enabled: true },
  "/v1/crm/set-settings": { enabled: "yes" },
  "/v1/crm/apply": { ok: false, conflict: "revision" },
  "/v1/crm/customers": { customers: [], next: null },
  "/v1/crm/payments": { payments: [], next: "" },
  "/v1/crm/activity": { activity: [], next: null },
  "/v1/crm/source-connect": { ok: true, id: null },
  "/v1/crm/source-disconnect": { ok: true },
  "/v1/crm/source-sync": { ok: true, id: "x" },
};

async function records(run: Run): Promise<void> {
  // Scope and input errors.
  await run("crm:overview", null);
  await run("crm:overview", []);
  await run("crm:overview", { serverId: "  " });
  await run("crm:overview", { serverId: "s".repeat(129) });
  await run("crm:overview", { serverId: 7 });
  await run("crm:customers", local());
  await run("crm:customers", local({ after: 0 }));
  await run("crm:customers", local({ after: 1, extra: true }));
  await run("crm:payments", local({ state: "late" }));
  await run("crm:payments", local({ state: "open", after: "" }));
  await run("crm:activity", local({}));
  await run("crm:apply", local({ kind: "tag-create", label: " VIP" }));
  await run("crm:apply", local({ kind: "nothing" }));
  await run("crm:source-connect", local({ kind: "paypal", key: "rk_test_1" }));
  await run("crm:source-sync", local({ sourceId: "" }));
  await run("crm:set-settings", local({ enabled: "yes" }));
  // Other servers.
  for (const method of Object.values(IPC_ENDPOINTS.crm).map((endpoint) => endpoint.channel)) {
    await run(method, { serverId: "old-server", payload: {} });
  }
  await run("crm:overview", { serverId: "crm-server" });
  await run("crm:settings", { serverId: "crm-server" });
  await run("crm:set-settings", { serverId: "crm-server", payload: { enabled: true } });
  await run("crm:apply", { serverId: "crm-server", payload: { kind: "tag-create", label: "Remote" } });
  await run("crm:customers", { serverId: "crm-server", payload: {} });
  await run("crm:payments", { serverId: "crm-server", payload: { state: "open" } });
  await run("crm:activity", { serverId: "crm-server", payload: { customerId: "c1" } });
  await run("crm:source-connect", { serverId: "crm-server", payload: { kind: "stripe", key: "rk_test_1" } });
  await run("crm:source-disconnect", { serverId: "crm-server", payload: { sourceId: "s1" } });
  await run("crm:source-sync", { serverId: "crm-server", payload: { sourceId: "s1" } });

  // Settings.
  await run("crm:settings", local());
  await run("crm:set-settings", local({ enabled: true }));
  await run("crm:set-settings", local({ enabled: true }));
  await run("crm:settings", local());
  await run("crm:overview", local());

  // Tags and statuses.
  const vip = idOf(await run("crm:apply", local({ kind: "tag-create", label: "VIP" })));
  await run("crm:apply", local({ kind: "tag-create", label: "vip" }));
  const late = idOf(await run("crm:apply", local({ kind: "tag-create", label: "Late payer" })));
  const trial = idOf(await run("crm:apply", local({ kind: "status-create", label: "Trial" })));
  await run("crm:apply", local({ kind: "status-create", label: "trial" }));
  await run("crm:apply", local({ kind: "status-rename", statusId: trial, label: "Trial period" }));
  await run("crm:apply", local({ kind: "status-rename", statusId: "lead", label: "Prospect" }));
  await run("crm:apply", local({ kind: "status-rename", statusId: "missing", label: "X" }));

  // Customers.
  const acme = idOf(
    await run(
      "crm:apply",
      local({
        kind: "customer-create",
        customer: {
          name: "Acme Çorp",
          contactName: "Ayşe Yılmaz",
          contactEmail: "AYSE@acme.example",
          billingEmail: "billing@acme.example",
          domain: "acme.example",
          notes: "Prefers transfer.\nCalls on Monday.",
          statusId: trial,
          method: "transfer",
          currency: "EUR",
          tagIds: [vip],
        },
      }),
    ),
  );
  const beta = idOf(
    await run("crm:apply", local({ kind: "customer-create", customer: { name: "Beta Ltd", currency: "USD" } })),
  );
  await run(
    "crm:apply",
    local({ kind: "customer-create", customer: { name: "Gamma", currency: "USD", statusId: "x" } }),
  );
  await run(
    "crm:apply",
    local({ kind: "customer-create", customer: { name: "Gamma", currency: "USD", tagIds: ["x"] } }),
  );
  await run(
    "crm:apply",
    local({ kind: "customer-update", customerId: acme, baseRevision: 1, patch: { phone: "+90 555 000 00 00" } }),
  );
  await run(
    "crm:apply",
    local({ kind: "customer-update", customerId: acme, baseRevision: 1, patch: { phone: "+90 555 111 11 11" } }),
  );
  await run(
    "crm:apply",
    local({
      kind: "customer-update",
      customerId: acme,
      baseRevision: 2,
      patch: { statusId: "customer", method: null },
    }),
  );
  await run(
    "crm:apply",
    local({ kind: "customer-update", customerId: "nobody", baseRevision: 1, patch: { notes: "" } }),
  );
  await run("crm:apply", local({ kind: "customer-tags", customerId: beta, tagIds: [late, vip] }));
  await run("crm:apply", local({ kind: "customer-tags", customerId: beta, tagIds: [] }));

  // Plans and payments.
  const monthly = idOf(
    await run(
      "crm:apply",
      local({
        kind: "plan-create",
        plan: { customerId: acme, name: "Support", amountMinor: 12_500, every: "month", startsOn: "2026-01-31" },
      }),
    ),
  );
  const once = idOf(
    await run(
      "crm:apply",
      local({
        kind: "plan-create",
        plan: { customerId: beta, name: "Setup", amountMinor: 50_000, every: "once", startsOn: "2026-07-01" },
      }),
    ),
  );
  await run(
    "crm:apply",
    local({
      kind: "plan-create",
      plan: { customerId: beta, name: "Yearly", amountMinor: 99_00, every: "year", startsOn: "2025-02-28" },
    }),
  );
  await run(
    "crm:apply",
    local({
      kind: "plan-create",
      plan: { customerId: "nobody", name: "X", amountMinor: 1, every: "quarter", startsOn: "2026-01-01" },
    }),
  );
  await run("crm:apply", local({ kind: "plan-update", planId: monthly, patch: { amountMinor: 15_000 } }));
  await run(
    "crm:apply",
    local({ kind: "plan-update", planId: monthly, patch: { every: "quarter", name: "Support+" } }),
  );
  await run("crm:apply", local({ kind: "plan-end", planId: monthly, endsOn: "2025-12-31" }));
  await run("crm:apply", local({ kind: "plan-end", planId: monthly, endsOn: "2026-09-30" }));
  const open = resultOf(await run("crm:payments", local({ state: "open", customerId: acme })));
  const openIds = idsOf(open.payments);
  await run("crm:payments", local({ state: "open" }));
  const manual = idOf(
    await run(
      "crm:apply",
      local({
        kind: "payment-create",
        payment: { customerId: beta, label: "Consulting", amountMinor: 30_000, dueOn: "2026-06-01", method: "cash" },
      }),
    ),
  );
  const paidNow = idOf(
    await run(
      "crm:apply",
      local({
        kind: "payment-create",
        payment: {
          customerId: beta,
          label: "Deposit",
          amountMinor: 5_000,
          dueOn: "2026-05-01",
          paidAt: "2026-05-02T09:30:00+03:00",
        },
      }),
    ),
  );
  await run(
    "crm:apply",
    local({ kind: "payment-update", paymentId: manual, patch: { amountMinor: 32_000, method: null } }),
  );
  await run("crm:apply", local({ kind: "payment-update", paymentId: paidNow, patch: { label: "Deposit 2" } }));
  await run(
    "crm:apply",
    local({
      kind: "payment-split",
      paymentId: manual,
      parts: [
        { amountMinor: 16_000, dueOn: "2026-06-01" },
        { amountMinor: 10_000, dueOn: "2026-07-01" },
      ],
    }),
  );
  await run(
    "crm:apply",
    local({
      kind: "payment-split",
      paymentId: manual,
      parts: [
        { amountMinor: 16_000, dueOn: "2026-06-01" },
        { amountMinor: 16_000, dueOn: "2026-07-01" },
      ],
    }),
  );
  await run("crm:apply", local({ kind: "payment-paid", paymentIds: openIds.slice(0, 2), paidAt: null }));
  await run(
    "crm:apply",
    local({ kind: "payment-paid", paymentIds: openIds.slice(0, 1), paidAt: "2026-06-10T08:00:00Z" }),
  );
  await run("crm:apply", local({ kind: "payment-paid", paymentIds: ["nobody"], paidAt: null }));
  await run("crm:payments", local({ state: "paid" }));
  await run("crm:payments", local({ state: "open", customerId: beta }));
  if (openIds[2]) await run("crm:apply", local({ kind: "payment-delete", paymentId: openIds[2] }));
  await run("crm:apply", local({ kind: "payment-delete", paymentId: paidNow }));
  await run("crm:apply", local({ kind: "plan-delete", planId: once }));
  await run("crm:apply", local({ kind: "plan-delete", planId: once }));

  // Statuses and tags in use, privacy, agents, proposals.
  await run("crm:apply", local({ kind: "status-delete", statusId: "lead", replaceWith: trial }));
  await run("crm:apply", local({ kind: "status-delete", statusId: trial, replaceWith: "nobody" }));
  await run("crm:apply", local({ kind: "status-delete", statusId: trial, replaceWith: "former" }));
  await run("crm:apply", local({ kind: "tag-delete", tagId: vip }));
  await run("crm:apply", local({ kind: "tag-delete", tagId: vip }));
  await run("crm:apply", local({ kind: "private-fields", fields: ["notes", "amounts", "phone"] }));
  await run("crm:apply", local({ kind: "agent-access", agentIds: ["agent-1", "agent-2"] }));
  await run("crm:apply", local({ kind: "proposal-decide", proposalId: "nobody", approve: true }));
  await run("crm:overview", local());
  await run("crm:customers", local({}));
  await run("crm:activity", local({ customerId: acme }));
  await run("crm:activity", local({ customerId: "nobody" }));
  await run("crm:apply", local({ kind: "customer-delete", customerId: beta }));
  await run("crm:apply", local({ kind: "customer-delete", customerId: beta }));
  await run("crm:customers", local({}));
  await run("crm:set-settings", local({ enabled: false }));
}

async function pages(run: Run): Promise<void> {
  const customer = idOf(
    await run("crm:apply", local({ kind: "customer-create", customer: { name: "Paged", currency: "TRY" } })),
  );
  for (let index = 0; index < 502; index += 1) {
    const day = String((index % 28) + 1).padStart(2, "0");
    await run(
      "crm:apply",
      local({
        kind: "payment-create",
        payment: {
          customerId: customer,
          label: `Part ${index}`,
          amountMinor: index * 7,
          dueOn: `2026-0${(index % 9) + 1}-${day}`,
        },
      }),
    );
  }
  const first = resultOf(await run("crm:payments", local({ state: "open" })));
  await run("crm:payments", local({ state: "open", after: first.next ?? null }));
  await run("crm:payments", local({ state: "open", after: "bm90IGEgY3Vyc29y" }));
  const ids = idsOf(first.payments);
  await run(
    "crm:apply",
    local({ kind: "payment-paid", paymentIds: ids.slice(0, 500), paidAt: "2026-06-01T10:00:00Z" }),
  );
  const paid = resultOf(await run("crm:payments", local({ state: "paid", customerId: customer })));
  await run("crm:payments", local({ state: "paid", customerId: customer, after: paid.next ?? null }));
  for (let index = 0; index < 104; index += 1) {
    await run(
      "crm:apply",
      local({
        kind: "customer-update",
        customerId: customer,
        baseRevision: index + 1,
        patch: { notes: `Note ${index}` },
      }),
    );
  }
  const activity = resultOf(await run("crm:activity", local({ customerId: customer })));
  await run("crm:activity", local({ customerId: customer, after: activity.next ?? null }));
  await run("crm:activity", local({ customerId: customer, after: "WzEsMl0" }));
  for (let index = 0; index < 500; index += 1) {
    await run(
      "crm:apply",
      local({ kind: "customer-create", customer: { name: `Customer ${index}`, currency: "USD" } }),
    );
  }
  const customers = resultOf(await run("crm:customers", local({})));
  await run("crm:customers", local({ after: customers.next ?? null }));
  await run("crm:customers", local({ after: 9_999 }));
}

const DAY = 24 * 60 * 60;
const NOON = Date.parse("2026-06-15T12:00:00Z") / 1000;
const query = (path: string, params: [string, string][]) => {
  const url = new URL(path, STRIPE_BASE);
  for (const [name, value] of params) url.searchParams.append(name, value);
  return `${url.pathname}${url.search}`;
};
const empty: StripeAnswer = { status: 200, body: { data: [], has_more: false } };
const page = (data: Json[], hasMore = false): StripeAnswer => ({ status: 200, body: { data, has_more: hasMore } });
const expand: [string, string][] = [["expand[]", "data.customer"]];
const limit: [string, string] = ["limit", "100"];
const since = String(NOON - 365 * DAY);

function probes(answer: StripeAnswer | null): StripeAnswers {
  return Object.fromEntries(
    ["customers", "invoices", "subscriptions", "products"].map((resource) => [
      query(`/v1/${resource}`, [["limit", "1"]]),
      answer,
    ]),
  );
}

function lists(answers: {
  active?: StripeAnswer[];
  pastDue?: StripeAnswer | null;
  trialing?: StripeAnswer | null;
  open?: StripeAnswer;
  uncollectible?: StripeAnswer;
  paid?: StripeAnswer;
  customers?: StripeAnswer;
}): StripeAnswers {
  const active = answers.active ?? [empty];
  const result: StripeAnswers = {};
  result[query("/v1/subscriptions", [...expand, ["status", "active"], limit])] = active[0] ?? empty;
  if (active[1]) {
    result[query("/v1/subscriptions", [...expand, ["status", "active"], limit, ["starting_after", "sub_1"]])] =
      active[1];
  }
  result[query("/v1/subscriptions", [...expand, ["status", "past_due"], limit])] = answers.pastDue ?? empty;
  result[query("/v1/subscriptions", [...expand, ["status", "trialing"], limit])] =
    answers.trialing === undefined ? empty : answers.trialing;
  result[query("/v1/invoices", [...expand, ["status", "open"], limit])] = answers.open ?? empty;
  result[query("/v1/invoices", [...expand, ["status", "uncollectible"], limit])] = answers.uncollectible ?? empty;
  result[query("/v1/invoices", [...expand, ["status", "paid"], ["created[gte]", since], limit])] =
    answers.paid ?? empty;
  result[query("/v1/customers", [limit])] = answers.customers ?? empty;
  return result;
}

const ada = { id: "cus_1", name: "Ada Lovelace", email: "ADA@example.com", phone: null, currency: "eur" };
const subscriptionOne: Json = {
  id: "sub_1",
  status: "active",
  customer: ada,
  currency: "eur",
  start_date: NOON - 40 * DAY,
  ended_at: null,
  cancel_at: null,
  canceled_at: null,
  items: {
    data: [
      {
        price: {
          nickname: null,
          unit_amount: 1500,
          product: "prod_1",
          recurring: { interval: "month", interval_count: 1 },
        },
        quantity: 2,
      },
      {
        price: {
          nickname: " Seats ",
          unit_amount: 99,
          product: { id: "prod_2", name: "Ignored" },
          recurring: { interval: "month", interval_count: 1, usage_type: "metered" },
        },
        quantity: 5,
      },
    ],
  },
};
const subscriptionTwo = {
  id: "sub_2",
  status: "active",
  customer: "cus_2",
  currency: "isk",
  start_date: NOON - 400 * DAY,
  cancel_at: NOON - 500 * DAY,
  items: {
    data: [
      { price: { unit_amount: 1_234_567, product: "prod_9", recurring: { interval: "year", interval_count: 1 } } },
    ],
  },
};
const subscriptionWeekly = {
  id: "sub_3",
  status: "trialing",
  customer: { id: "cus_1", deleted: false, name: "Ada Lovelace" },
  currency: "eur",
  start_date: NOON,
  items: {
    data: [{ price: { unit_amount: 100, product: "prod_1", recurring: { interval: "week", interval_count: 1 } } }],
  },
};
const invoiceOpen = {
  id: "in_1",
  number: "INV-0001",
  status: "open",
  customer: ada,
  currency: "eur",
  amount_due: 3000,
  amount_paid: 0,
  due_date: NOON + 10 * DAY,
  created: NOON - DAY,
  parent: { subscription_details: { subscription: "sub_1" } },
};
const invoicePaid = {
  id: "in_2",
  number: "",
  status: "paid",
  customer: "cus_2",
  currency: "jpy",
  amount_due: 5000,
  amount_paid: 5000,
  due_date: null,
  created: NOON - 30 * DAY,
  status_transitions: { paid_at: NOON - 29 * DAY },
  parent: { subscription_details: { subscription: { id: "sub_2" } } },
};
const invoiceZero = { ...invoicePaid, id: "in_3", amount_due: 0, amount_paid: 0 };

async function stripe(run: Run): Promise<void> {
  await run("crm:set-settings", local({ enabled: true }));
  await run("crm:source-connect", local({ kind: "stripe", key: "sk_test_secret" }));
  await run("crm:source-connect", local({ kind: "stripe", key: "rk_test_bad-key" }));
  await run("crm:source-connect", local({ kind: "stripe", key: "rk_test_abc" }), {
    stripe: probes({ status: 401, body: {} }),
  });
  await run("crm:source-connect", local({ kind: "stripe", key: "rk_test_abc" }), {
    stripe: probes({ status: 403, body: {} }),
  });
  await run("crm:source-connect", local({ kind: "stripe", key: "rk_test_abc" }), {
    stripe: probes({ status: 429, body: {} }),
  });
  await run("crm:source-connect", local({ kind: "stripe", key: "rk_test_abc" }), {
    stripe: probes({ status: 500, body: {} }),
  });
  await run("crm:source-connect", local({ kind: "stripe", key: "rk_test_abc" }), {
    stripe: probes({ status: 200, body: "not json" }),
  });
  await run("crm:source-connect", local({ kind: "stripe", key: "rk_test_abc" }), {
    stripe: probes({ status: 200, body: { data: {} } }),
  });
  await run("crm:source-connect", local({ kind: "stripe", key: "  rk_test_AbCd1234  " }), {
    wait: 2,
    stripe: {
      ...probes(empty),
      "/v1/account": {
        status: 200,
        body: {
          default_currency: "eur",
          business_profile: { name: "Acme Inc" },
          settings: { dashboard: { display_name: "" } },
        },
      },
      "/v1/products/prod_1": { status: 200, body: { id: "prod_1", name: "Gold" } },
      "/v1/customers/cus_2": { status: 200, body: { id: "cus_2", name: "Bob", email: "bob@example.com" } },
      ...lists({
        active: [page([subscriptionOne], true), page([subscriptionTwo])],
        trialing: page([subscriptionWeekly]),
        pastDue: null,
        open: page([invoiceOpen]),
        paid: page([invoicePaid, invoiceZero]),
        customers: page([ada, { id: "cus_3", deleted: true }, { id: "cus_4", name: "Cem", email: "ada@example.com" }]),
      }),
    },
  });
  const overview = resultOf(await run("crm:overview", local()));
  const source = idsOf(overview.sources)[0] ?? "missing";
  await run("crm:source-connect", local({ kind: "stripe", key: "rk_test_other" }), { stripe: probes(empty) });
  await run("crm:customers", local({}));
  await run("crm:payments", local({ state: "open" }));
  await run("crm:payments", local({ state: "paid" }));
  // The open invoice is gone from the lists: the sync reads it alone, now paid.
  await run("crm:source-sync", local({ sourceId: source }), {
    wait: 2,
    stripe: {
      ...lists({ active: [page([subscriptionOne])], customers: page([ada]) }),
      "/v1/invoices/in_1?expand%5B%5D=customer": {
        status: 200,
        body: { ...invoiceOpen, status: "paid", amount_paid: 3000, status_transitions: { paid_at: NOON - 2 * DAY } },
      },
    },
  });
  await run("crm:payments", local({ state: "paid" }));
  await run("crm:overview", local());
  // A sync that fails: the key is refused, then the rate limit, then a body that does not fit.
  await run("crm:source-sync", local({ sourceId: source }), {
    wait: 2,
    stripe: { "/v1/account": { status: 401, body: {} } },
  });
  await run("crm:overview", local());
  await run("crm:source-sync", local({ sourceId: source }), {
    wait: 2,
    stripe: { "/v1/account": { status: 403, body: {} }, ...lists({ active: [{ status: 429, body: {} }] }) },
  });
  await run("crm:overview", local());
  await run("crm:source-sync", local({ sourceId: source }), {
    wait: 2,
    stripe: lists({ active: [page([{ id: "sub_x" }])] }),
  });
  await run("crm:overview", local());
  await run("crm:source-sync", local({ sourceId: "nobody" }));
  await run("crm:source-disconnect", local({ sourceId: source }));
  await run("crm:source-disconnect", local({ sourceId: source }));
  await run("crm:overview", local());
  await run("crm:customers", local({}));
}

const SCENARIOS: { name: string; clock: string; script: (run: Run) => Promise<void> }[] = [
  { name: "records", clock: "2026-06-15T12:00:00.000Z", script: records },
  { name: "pages", clock: "2026-06-15T12:00:00.000Z", script: pages },
  { name: "stripe", clock: "2026-06-15T12:00:00.000Z", script: stripe },
];

const fileOf = (name: string) => join(fixtureDir, `crm-${name}.json`);

describe("CRM channel fixtures", () => {
  if (process.env.CRM_WRITE_FIXTURES === "1") {
    it("writes the fixtures", { timeout: 300_000 }, async () => {
      mkdirSync(fixtureDir, { recursive: true });
      for (const scenario of SCENARIOS) {
        const fixture = await record(scenario.name, scenario.clock, scenario.script);
        writeFileSync(fileOf(scenario.name), `${JSON.stringify(fixture, null, 1)}\n`);
      }
    });
    return;
  }

  it("has a fixture for every scenario", () => {
    const files = readdirSync(fixtureDir).filter((file) => file.endsWith(".json"));
    expect(files.sort()).toEqual(SCENARIOS.map((scenario) => `crm-${scenario.name}.json`).sort());
  });

  for (const scenario of SCENARIOS) {
    it(`the ${scenario.name} fixture matches what the TypeScript code does now`, { timeout: 300_000 }, async () => {
      const stored: Fixture = JSON.parse(readFileSync(fileOf(scenario.name), "utf8"));
      expect(await record(scenario.name, scenario.clock, scenario.script)).toEqual(stored);
    });
  }
});
