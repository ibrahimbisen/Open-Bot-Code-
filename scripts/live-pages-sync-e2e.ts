import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";
import { resolve } from "node:path";
import { Effect, Result } from "effect";
import type { CloudSyncRecord } from "../src/main/cloud-sync-store";
import { parseMultistatus } from "../src/main/live-pages/dav-multistatus";
import {
  decodeLiveText,
  encodeLiveApp,
  LIVE_STORAGE_MAX_BYTES,
  parseLiveApp,
  sameLiveStorage,
} from "../src/main/live-pages/live-app-file";
import { createLiveAppSession } from "../src/main/live-pages/live-app-session";
import { createLiveDocSession } from "../src/main/live-pages/live-doc-session";
import {
  type LiveAppPage,
  type LiveAppSession,
  type LiveDocPage,
  type LiveDocSession,
  type LivePagesDav,
  LivePagesError,
  type LiveSessionStatus,
  type LiveStorage,
} from "../src/main/live-pages/live-page-types";
import { createLivePagesDav } from "../src/main/live-pages/live-pages-dav";

const OUT = resolve(import.meta.dirname, "../.codebot-build/live-pages-sync-e2e");
const SEED = Number(process.argv[2] ?? 1);
const ROUNDS = Number(process.argv[3] ?? 6);
const POLL_MS = 15;
const PASSWORDS: Record<string, string> = { ann: "ann-app-password-91c4", bob: "bob-app-password-27e8" };
const HTML = "<!doctype html><title>Board</title><script>start()</script>";

interface Fuzz {
  seed: number;
  kind: string;
  edits: number;
  saves: number;
  refusedSaves: number;
  faults: number;
  reloads: number;
  droppedInReloadWindow: number;
}
const report: { seed: number; checks: string[]; fuzz: Fuzz[]; passed: boolean; failure?: string } = {
  seed: SEED,
  checks: [],
  fuzz: [],
  passed: false,
};
const leaks: string[] = [];
const check = (name: string, ok: boolean) => {
  assert.ok(ok, name);
  report.checks.push(name);
};
const hasPassword = (text: string) =>
  Object.entries(PASSWORDS).some(
    ([user, password]) =>
      text.includes(password) || text.includes(Buffer.from(`${user}:${password}`).toString("base64")),
  );

type Random = () => number;
function seeded(seed: number): Random {
  let state = (seed * 0x9e3779b1) >>> 0 || 1;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const pick = <A>(random: Random, values: readonly A[]): A => {
  const value = values[Math.floor(random() * values.length)];
  assert.ok(value !== undefined);
  return value;
};

async function until(name: string, done: () => boolean, timeoutMs = 20_000, detail = () => ""): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!done()) {
    if (Date.now() > deadline) throw new Error(`Timed out: ${name} ${detail()}`);
    await new Promise((next) => setTimeout(next, 3));
  }
}

async function listen(http: Server): Promise<string> {
  await new Promise<void>((ready) => http.listen(0, "127.0.0.1", ready));
  const address: AddressInfo | string | null = http.address();
  assert.ok(address && typeof address === "object");
  return `http://127.0.0.1:${address.port}`;
}

interface StoredFile {
  bytes: Buffer;
  etag: string;
  fileId: number;
  owner: string;
  mtime: number;
}
interface Faults {
  latencyMs: number;
  rate: number;
}
type PutFault = "landed-offline" | "landed-drop" | "landed-503" | "drop" | "503" | "412";
type AnswerMode = "normal" | "no-etag-header" | "truncated" | "huge" | "redirect" | "html";

class FakeNextcloud {
  readonly files = new Map<string, StoredFile>();
  readonly readOnly = new Set<string>();
  readonly offline = new Set<string>();
  readonly refused = new Set<string>();
  readonly requests = new Map<string, number>();
  readonly saves = new Map<string, number>();
  readonly versions = new Map<string, string[]>();
  readonly queuedPutFaults: PutFault[] = [];
  readonly violations: string[] = [];
  readonly searches: number[] = [];
  faults: Faults = { latencyMs: 0, rate: 0 };
  random: Random = seeded(1);
  faultCount = 0;
  answer: AnswerMode = "normal";
  ignoreFirstResult = false;
  redirectTo = "";
  heldPut: Promise<void> | null = null;
  #nextId = 1;
  readonly #http = createServer((request, response) => {
    void this.#handle(request, response).catch((error: unknown) => {
      this.violations.push(`fake server failed: ${String(error)}`);
      response.destroy();
    });
  });
  origin = "";

  async start(): Promise<void> {
    this.origin = await listen(this.#http);
  }

  stop(): void {
    this.#http.closeAllConnections();
    this.#http.close();
  }

  count(user: string, method: string): number {
    return this.requests.get(`${user} ${method}`) ?? 0;
  }

  write(path: string, bytes: Buffer | string, owner = "ann"): StoredFile {
    const id = this.#nextId++;
    const previous = this.files.get(path);
    const file: StoredFile = {
      bytes: Buffer.from(bytes),
      etag: `e${id.toString(16)}`,
      fileId: previous?.fileId ?? id,
      owner: previous?.owner ?? owner,
      mtime: 1_700_000_000_000 + id * 1000,
    };
    this.files.set(path, file);
    this.versions.set(path, [...(this.versions.get(path) ?? []), file.bytes.toString("utf8")]);
    return file;
  }

  text(path: string): string {
    const file = this.files.get(path);
    assert.ok(file, `${path} is on the server`);
    return file.bytes.toString("utf8");
  }

  storage(path: string): LiveStorage {
    const contents = parseLiveApp(this.text(path));
    assert.ok(contents.kind === "app", `${path} has readable data`);
    return contents.storage;
  }

  async #handle(request: IncomingMessage, response: ServerResponse): Promise<void> {
    const chunks: Buffer[] = [];
    for await (const chunk of request) chunks.push(Buffer.from(chunk));
    const body = Buffer.concat(chunks);
    const user = this.#user(request);
    const method = request.method ?? "";
    this.requests.set(`${user ?? "unknown"} ${method}`, this.count(user ?? "unknown", method) + 1);
    if (user !== null && this.offline.has(user)) return void request.socket.destroy();
    if (user === null || this.refused.has(user)) return this.#end(response, 401);
    if (this.faults.latencyMs > 0) await new Promise((next) => setTimeout(next, this.random() * this.faults.latencyMs));
    if (this.answer === "redirect") {
      response.writeHead(307, { Location: this.redirectTo });
      return void response.end();
    }
    if (method === "SEARCH") return this.#search(request, response, user, body.toString("utf8"));
    const prefix = `/cloud/remote.php/dav/files/${user}/`;
    const url = request.url ?? "";
    if (!url.startsWith(prefix)) return this.#end(response, 404);
    const path = `/${url.slice(prefix.length).split("/").map(decodeURIComponent).join("/")}`;
    if (method === "GET") return this.#get(request, response, path);
    if (method === "PROPFIND") return this.#propfind(request, response, user, path);
    if (method === "PUT") return this.#put(request, response, user, path, body);
    return this.#end(response, 405);
  }

  #user(request: IncomingMessage): string | null {
    const header = request.headers.authorization ?? "";
    const [user = "", password = ""] = Buffer.from(header.replace(/^Basic /u, ""), "base64")
      .toString("utf8")
      .split(/:(.*)/su);
    return PASSWORDS[user] === password ? user : null;
  }

  #end(
    response: ServerResponse,
    status: number,
    headers: Record<string, string> = {},
    body: string | Buffer = "",
  ): void {
    response.writeHead(status, { ...headers, "Content-Length": String(Buffer.byteLength(body)) });
    response.end(body);
  }

  #faulted(request: IncomingMessage, response: ServerResponse): boolean {
    if (this.random() >= this.faults.rate) return false;
    this.faultCount += 1;
    if (this.random() < 0.5) request.socket.destroy();
    else this.#end(response, pick(this.random, [500, 502, 503]));
    return true;
  }

  #get(request: IncomingMessage, response: ServerResponse, path: string): void {
    if (this.#faulted(request, response)) return;
    const file = this.files.get(path);
    if (!file) {
      this.#end(response, 404);
      return;
    }
    if (this.answer === "html") {
      this.#end(response, 200, { "Content-Type": "text/html" }, "<p>Sign in</p>");
      return;
    }
    const etag: Record<string, string> =
      this.answer === "no-etag-header" ? {} : { "OC-ETag": `"${file.etag}"`, ETag: `W/"${file.etag}-gzip"` };
    if (this.answer === "truncated" || this.answer === "huge") {
      const length = this.answer === "huge" ? 1024 ** 3 : file.bytes.length;
      response.writeHead(200, { ...etag, "Content-Length": String(length) });
      response.write(file.bytes.subarray(0, Math.floor(file.bytes.length / 2)), () => {
        if (this.answer === "truncated") request.socket.destroy();
      });
      return;
    }
    this.#end(response, 200, etag, file.bytes);
  }

  #propfind(request: IncomingMessage, response: ServerResponse, user: string, path: string): void {
    if (this.#faulted(request, response)) return;
    const file = this.files.get(path);
    if (!file) {
      this.#end(response, 404);
      return;
    }
    if (request.headers.depth !== "0") this.violations.push("PROPFIND without Depth: 0");
    const permissions = this.readOnly.has(user) ? "SRG" : "RGDNVW";
    this.#multistatus(
      response,
      `<d:response><d:href>${request.url}</d:href><d:propstat><d:prop><d:getetag>&quot;${file.etag}&quot;</d:getetag>` +
        `<d:resourcetype/><oc:permissions>${permissions}</oc:permissions></d:prop>` +
        "<d:status>HTTP/1.1 200 OK</d:status></d:propstat><d:propstat><d:prop><oc:size/></d:prop>" +
        "<d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response>",
    );
  }

  #multistatus(response: ServerResponse, inner: string): void {
    this.#end(
      response,
      207,
      { "Content-Type": "application/xml; charset=utf-8" },
      `<?xml version="1.0"?>\n<d:multistatus xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns">${inner}</d:multistatus>`,
    );
  }

  async #put(
    request: IncomingMessage,
    response: ServerResponse,
    user: string,
    path: string,
    body: Buffer,
  ): Promise<void> {
    if (this.heldPut) await this.heldPut;
    const match = request.headers["if-match"];
    const none = request.headers["if-none-match"];
    if ((match === undefined) === (none !== "*")) this.violations.push(`PUT of ${path} without one precondition`);
    if (request.headers["content-type"] !== "text/html; charset=utf-8") this.violations.push("PUT content type");
    const fault = this.queuedPutFaults.shift() ?? this.#putFault();
    if (fault !== undefined) this.faultCount += 1;
    if (fault === "drop") return void request.socket.destroy();
    if (fault === "503") return this.#end(response, 503);
    if (this.readOnly.has(user)) return this.#end(response, 403);
    const file = this.files.get(path);
    const blocked = match === undefined ? file !== undefined : !file || match !== `"${file.etag}"`;
    if (blocked || fault === "412") {
      this.saves.set("refused", (this.saves.get("refused") ?? 0) + 1);
      return this.#end(response, 412);
    }
    const saved = this.write(path, body, user);
    this.saves.set(user, (this.saves.get(user) ?? 0) + 1);
    if (fault === "landed-offline") this.offline.add(user);
    if (fault === "landed-drop" || fault === "landed-offline") return void request.socket.destroy();
    if (fault === "landed-503") return this.#end(response, 503);
    const etag: Record<string, string> =
      this.answer === "no-etag-header" ? {} : { "OC-ETag": `"${saved.etag}"`, ETag: `"${saved.etag}"` };
    this.#end(response, 204, etag);
  }

  #putFault(): PutFault | undefined {
    if (this.random() >= this.faults.rate) return undefined;
    return pick<PutFault>(this.random, ["landed-drop", "landed-503", "drop", "503", "412"]);
  }

  #search(request: IncomingMessage, response: ServerResponse, user: string, body: string): void {
    if (request.url !== "/cloud/remote.php/dav/") {
      this.#end(response, 404);
      return;
    }
    if (/<d:order><d:prop><oc:fileid\/>/u.test(body)) {
      this.#end(response, 400, {}, "property is not sortable");
      return;
    }
    if (!body.includes(`<d:href>/files/${user}</d:href>`)) {
      this.#end(response, 403);
      return;
    }
    const prefix = /xmlns:([a-z]+)="https:\/\/github\.com\/icewind1991\/SearchDAV\/ns"/u.exec(body)?.[1] ?? "none";
    const limit = Number(/<d:nresults>(\d+)<\/d:nresults>/u.exec(body)?.[1] ?? 100);
    const first = Number(new RegExp(`<${prefix}:firstresult>(\\d+)<`, "u").exec(body)?.[1] ?? 0);
    this.searches.push(first);
    const found = [...this.files]
      .filter(([path]) => path.toLowerCase().endsWith(".live"))
      .sort(([a], [b]) => (a.slice(a.lastIndexOf("/")) < b.slice(b.lastIndexOf("/")) ? -1 : 1));
    const from = this.ignoreFirstResult ? 0 : first;
    this.#multistatus(
      response,
      found
        .slice(from, from + limit)
        .map(([path, file]) => {
          const href = `/cloud/remote.php/dav/files/${user}${path.split("/").map(encodeURIComponent).join("/")}`;
          return (
            `<d:response><d:href>${href}</d:href><d:propstat><d:prop><oc:fileid>${file.fileId}</oc:fileid>` +
            `<d:getlastmodified>${new Date(file.mtime).toUTCString()}</d:getlastmodified>` +
            `<oc:owner-id>${file.owner}</oc:owner-id><oc:owner-display-name><![CDATA[${file.owner} & co]]></oc:owner-display-name>` +
            `<oc:permissions>${file.owner === user ? "RGDNVW" : "SRG"}</oc:permissions><d:resourcetype/></d:prop>` +
            "<d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
          );
        })
        .join(""),
    );
  }
}

const server = new FakeNextcloud();

interface Account {
  user: string;
  dav: LivePagesDav;
  signedIn: boolean;
  unauthorized: number;
  record: () => CloudSyncRecord | null;
}
function account(user: string, password = PASSWORDS[user] ?? ""): Account {
  const record: CloudSyncRecord = {
    serverUrl: `${server.origin}/cloud`,
    loginName: user,
    userId: user,
    appPassword: password,
  };
  const value: Account = {
    user,
    signedIn: true,
    unauthorized: 0,
    record: () => (value.signedIn ? record : null),
    dav: createLivePagesDav({
      fetch: (url, init) => fetch(url, init),
      record: () => value.record(),
      onUnauthorized: () => {
        value.unauthorized += 1;
      },
    }),
  };
  return value;
}

async function failureOf<A>(operation: Effect.Effect<A, LivePagesError>): Promise<LivePagesError> {
  const result = await Effect.runPromise(Effect.result(operation));
  assert.ok(Result.isFailure(result), "the operation fails");
  const error = result.failure;
  assert.ok(error instanceof LivePagesError);
  const shown = `${String(error)} ${JSON.stringify(error)} ${error.stack ?? ""} ${String(error.cause)}`;
  if (hasPassword(shown)) leaks.push(shown);
  return error;
}

interface AppPageOptions {
  random: Random;
  updatesLive: boolean;
  latencyMs: number;
}

class FakeAppPage implements LiveAppPage {
  readonly #options: AppPageOptions;
  session: LiveAppSession | null = null;
  html = "";
  restore: string | null = null;
  focused = false;
  hung = false;
  loads = 0;
  liveUpdates = 0;
  dropped = 0;
  #data = new Map<string, string>();
  #reported: LiveStorage = new Map();
  #timer: ReturnType<typeof setTimeout> | null = null;

  constructor(options: AppPageOptions) {
    this.#options = options;
  }

  get data(): ReadonlyMap<string, string> {
    return this.#data;
  }

  load(input: { html: string; storage: LiveStorage; restore: string | null }): void {
    if (this.loads > 0 && !sameLiveStorage(this.#data, this.#reported)) this.dropped += 1;
    this.#stopTimer();
    this.loads += 1;
    this.html = input.html;
    this.restore = input.restore;
    this.#data = new Map(input.storage);
    this.#reported = new Map(input.storage);
  }

  set(key: string, value: string | null): void {
    if (value === null) this.#data.delete(key);
    else this.#data.set(key, value);
    this.#stopTimer();
    this.#timer = setTimeout(() => this.#report(), 1 + this.#options.random() * 12);
  }

  close(): void {
    this.#stopTimer();
  }

  dump(): Effect.Effect<LiveStorage | null> {
    return this.#answer(() => {
      this.#stopTimer();
      this.#reported = new Map(this.#data);
      return this.#reported;
    });
  }

  editing(): Effect.Effect<boolean> {
    return this.#answer(() => this.focused);
  }

  tryLive(next: LiveStorage, previous: LiveStorage): Effect.Effect<"live" | "changed" | "reload"> {
    return this.#answer(() => {
      const same = this.#data.size === previous.size && [...previous].every(([k, v]) => this.#data.get(k) === v);
      if (!same) return "changed";
      if (!this.#options.updatesLive) return "reload";
      this.liveUpdates += 1;
      this.#data = new Map(next);
      this.#reported = new Map(next);
      return "live";
    });
  }

  uiState(): Effect.Effect<string | null> {
    return this.#answer(() => JSON.stringify({ scroll: [0, this.loads] }));
  }

  #answer<A>(read: () => A): Effect.Effect<A> {
    return Effect.callback<A>((resume) => {
      if (this.hung) return;
      const timer = setTimeout(() => resume(Effect.succeed(read())), this.#options.random() * this.#options.latencyMs);
      return Effect.sync(() => clearTimeout(timer));
    });
  }

  #report(): void {
    this.#timer = null;
    this.#reported = new Map(this.#data);
    this.session?.storageChanged(this.#reported);
  }

  #stopTimer(): void {
    if (this.#timer) clearTimeout(this.#timer);
    this.#timer = null;
  }
}

interface OpenApp {
  account: Account;
  page: FakeAppPage;
  session: LiveAppSession;
  statuses: LiveSessionStatus[];
  phase: () => LiveSessionStatus["phase"] | null;
}
const openSessions: (LiveAppSession | LiveDocSession)[] = [];

function noteStatus(statuses: LiveSessionStatus[], status: LiveSessionStatus): void {
  statuses.push(status);
  if (hasPassword(JSON.stringify(status))) leaks.push(JSON.stringify(status));
}

async function openApp(
  who: Account,
  path: string,
  options: Partial<AppPageOptions> & { pollMs?: number } = {},
): Promise<OpenApp> {
  const page = new FakeAppPage({ random: seeded(7), updatesLive: true, latencyMs: 0, ...options });
  const statuses: LiveSessionStatus[] = [];
  const file = await Effect.runPromise(who.dav.get(path));
  const session = createLiveAppSession({
    dav: who.dav,
    page,
    path,
    file,
    onStatus: (status) => noteStatus(statuses, status),
    pollMs: options.pollMs ?? POLL_MS,
  });
  page.session = session;
  openSessions.push(session);
  await Effect.runPromise(session.start());
  return { account: who, page, session, statuses, phase: () => statuses.at(-1)?.phase ?? null };
}

async function close(app: { session: LiveAppSession | LiveDocSession; page: { close(): void } }): Promise<void> {
  await Effect.runPromise(app.session.flush());
  await Effect.runPromise(app.session.dispose());
  app.page.close();
}

const mapOf = (value: Record<string, string>): LiveStorage => new Map(Object.entries(value));
const pollsOf = (who: Account) => server.count(who.user, "PROPFIND");
async function polled(who: Account, times = 4): Promise<void> {
  const target = pollsOf(who) + times;
  await until(`${who.user} polls`, () => pollsOf(who) >= target);
}
type Row = Record<string, string | number>;
function rowsOf(storage: ReadonlyMap<string, string>): Row[] {
  const value: Row[] | null = JSON.parse(storage.get("rows") ?? "null");
  return value ?? [];
}
function objectOf(storage: ReadonlyMap<string, string>, key: string): Record<string, number> {
  const value: Record<string, number> | null = JSON.parse(storage.get(key) ?? "null");
  return value ?? {};
}
function tagsOf(storage: ReadonlyMap<string, string>): string[] {
  const value: string[] | null = JSON.parse(storage.get("tags") ?? "null");
  return value ?? [];
}

class Editor {
  readonly expected = new Map<string, string | null>();
  readonly #app: OpenApp;
  readonly #random: Random;
  #next = 0;
  edits = 0;

  constructor(app: OpenApp, random: Random) {
    this.#app = app;
    this.#random = random;
  }

  step(): void {
    const user = this.#app.account.user;
    const data = this.#app.page.data;
    const value = Math.floor(this.#random() * 3);
    const choice = Math.floor(this.#random() * 8);
    this.edits += 1;
    if (choice === 0) {
      this.#set(`flag:${user}`, String(value));
      return;
    }
    if (choice === 1) {
      this.#toggleKey(`note:${user}:${value}`, data);
      return;
    }
    if (choice === 2) {
      const object = { ...objectOf(data, "ratings"), [`${user}${value}`]: Math.floor(this.#random() * 3) };
      this.expected.set(`ratings/${user}${value}`, JSON.stringify(object[`${user}${value}`]));
      this.#app.page.set("ratings", JSON.stringify(object));
      return;
    }
    if (choice === 3) {
      this.#toggleTag(`${user}-${value}`, data);
      return;
    }
    const rows = rowsOf(data);
    if (choice === 4 || rows.length === 0) {
      const id = `${user}${this.#next++}`;
      this.expected.set(`row/${id}`, "present");
      this.#app.page.set("rows", JSON.stringify([...rows, { id, text: id }]));
      return;
    }
    if (choice === 5) {
      const mine = rows.find((row) => String(row.id).startsWith(user) && row.keep === undefined);
      if (!mine) return;
      this.expected.set(`row/${mine.id}`, null);
      this.#app.page.set("rows", JSON.stringify(rows.filter((row) => row !== mine)));
      return;
    }
    const shared = rows.filter((row) => row.keep === 1);
    if (shared.length === 0) return;
    const row = pick(this.#random, shared);
    row[`by-${user}`] = value;
    this.expected.set(`cell/${row.id}/by-${user}`, String(value));
    this.#app.page.set("rows", JSON.stringify(rows));
  }

  mismatches(storage: LiveStorage): string[] {
    const rows = new Map(rowsOf(storage).map((row) => [String(row.id), row]));
    const bad: string[] = [];
    for (const [cell, wanted] of this.expected) {
      const [kind = "", first = "", second = ""] = cell.split("/");
      let actual: string | null;
      if (kind === "row") actual = rows.has(first) ? "present" : null;
      else if (kind === "cell") actual = String(rows.get(first)?.[second]);
      else if (kind === "tag") actual = tagsOf(storage).includes(first) ? "present" : null;
      else if (kind === "ratings") actual = JSON.stringify(objectOf(storage, "ratings")[first]);
      else actual = storage.get(cell) ?? null;
      if (actual !== wanted) bad.push(`${cell}: wanted ${wanted}, got ${actual}`);
    }
    return bad;
  }

  #set(key: string, value: string | null): void {
    this.expected.set(key, value);
    this.#app.page.set(key, value);
  }

  #toggleKey(key: string, data: ReadonlyMap<string, string>): void {
    this.#set(key, data.has(key) ? null : "1");
  }

  #toggleTag(tag: string, data: ReadonlyMap<string, string>): void {
    const tags = tagsOf(data);
    const has = tags.includes(tag);
    this.expected.set(`tag/${tag}`, has ? null : "present");
    this.#app.page.set("tags", JSON.stringify(has ? tags.filter((known) => known !== tag) : [...tags, tag]));
  }
}

async function runEdits(step: () => void, count: number, random: Random, maxPauseMs: number): Promise<void> {
  for (let done = 0; done < count; done++) {
    await new Promise((next) => setTimeout(next, random() * maxPauseMs));
    step();
  }
}

async function interruptions(who: Account, random: Random, running: () => boolean): Promise<void> {
  while (running()) {
    await new Promise((next) => setTimeout(next, 40 + random() * 160));
    server.offline.add(who.user);
    await new Promise((next) => setTimeout(next, random() * 90));
    server.offline.delete(who.user);
  }
}

async function fuzzApps(seed: number): Promise<void> {
  const random = seeded(seed);
  const path = `/Shared/Fuzz ${seed}.live`;
  const seedRows = Array.from({ length: 6 }, (_, index) => ({ id: `s${index}`, keep: 1 }));
  server.write(path, encodeLiveApp(HTML, mapOf({ rows: JSON.stringify(seedRows) })));
  server.random = seeded(seed + 1000);
  server.saves.clear();
  server.faultCount = 0;
  const ann = account("ann");
  const bob = account("bob");
  const style = () => ({ random: seeded(Math.floor(random() * 1e9)), updatesLive: random() < 0.35, latencyMs: 4 });
  const a = await openApp(ann, path, style());
  const b = await openApp(bob, path, style());
  const pauseMs = 8 + random() * 60;
  const editorA = new Editor(a, seeded(seed + 1));
  const editorB = new Editor(b, seeded(seed + 2));
  server.faults = { latencyMs: 2 + random() * 14, rate: 0.08 + random() * 0.3 };
  let running = true;
  const network = [interruptions(ann, random, () => running), interruptions(bob, random, () => running)];
  const focus = setInterval(() => {
    for (const app of [a, b]) {
      app.page.focused = random() < 0.15;
      if (!app.page.focused) app.session.pageIdle();
    }
  }, 25);
  await Promise.all([
    runEdits(() => editorA.step(), 160, random, pauseMs),
    runEdits(() => editorB.step(), 160, random, pauseMs),
  ]);
  clearInterval(focus);
  running = false;
  await Promise.all(network);
  a.page.focused = false;
  b.page.focused = false;
  server.faults = { latencyMs: 0, rate: 0 };
  const settled = () =>
    sameLiveStorage(a.page.data, server.storage(path)) && sameLiveStorage(b.page.data, server.storage(path));
  await until(`seed ${seed} converges`, settled, 20_000, () => `${a.phase()} ${b.phase()}`);
  await polled(ann);
  await polled(bob);
  report.fuzz.push({
    seed,
    kind: "app",
    edits: editorA.edits + editorB.edits,
    saves: (server.saves.get("ann") ?? 0) + (server.saves.get("bob") ?? 0),
    refusedSaves: server.saves.get("refused") ?? 0,
    faults: server.faultCount,
    reloads: a.page.loads + b.page.loads - 2,
    droppedInReloadWindow: a.page.dropped + b.page.dropped,
  });
  assert.ok(settled(), `seed ${seed} stays converged`);
  const lost = [...editorA.mismatches(server.storage(path)), ...editorB.mismatches(server.storage(path))];
  assert.deepEqual(lost, [], `seed ${seed} loses no edit`);
  assert.equal(a.page.dropped + b.page.dropped, 0, `seed ${seed}: no edit is dropped by a reload`);
  await close(a);
  await close(b);
}

async function appScenarios(): Promise<void> {
  const ann = account("ann");
  const bob = account("bob");
  const two = async (name: string, storage: Record<string, string>, options: Partial<AppPageOptions> = {}) => {
    const path = `/Shared/${name}.live`;
    server.write(path, encodeLiveApp(HTML, mapOf(storage)));
    return { path, a: await openApp(ann, path, options), b: await openApp(bob, path, options) };
  };

  {
    const { path, a, b } = await two("delete", { x: "1", y: "1" });
    a.page.set("x", null);
    await until("the delete arrives", () => !b.page.data.has("x"));
    b.page.set("z", "1");
    await until("the next edit arrives", () => a.page.data.get("z") === "1");
    await polled(ann);
    check("a deleted key stays deleted", !server.storage(path).has("x") && !a.page.data.has("x"));
    server.offline.add("ann").add("bob");
    a.page.set("y", null);
    b.page.set("y", "edited");
    await until("both are offline", () => a.phase() === "offline-changes" && b.phase() === "offline-changes");
    server.offline.clear();
    await until("the edit wins", () => a.page.data.get("y") === "edited" && b.page.data.get("y") === "edited");
    await polled(ann);
    check("an edit beats a delete", server.storage(path).get("y") === "edited");
    await close(a);
    await close(b);
  }

  {
    const { path, a, b } = await two("offline", { x: "1" });
    server.offline.add("ann");
    a.page.set("x", "offline edit");
    b.page.set("other", "online edit");
    await until("ann is offline", () => a.phase() === "offline-changes");
    await until("bob saved", () => server.storage(path).get("other") === "online edit");
    check("offline edits stay in the page", a.page.data.get("x") === "offline edit");
    server.offline.clear();
    await until("both edits are saved", () => {
      const now = server.storage(path);
      return now.get("x") === "offline edit" && now.get("other") === "online edit";
    });
    await until("both pages have both edits", () => sameLiveStorage(a.page.data, b.page.data));
    check("offline edits merge when the server is back", true);
    await close(a);
    await close(b);
  }

  {
    server.readOnly.add("bob");
    const { path, a, b } = await two("read-only", { x: "1" });
    await until("bob is read only", () => b.phase() === "read-only");
    const before = server.count("bob", "PUT");
    b.page.set("x", "not allowed");
    await polled(bob, 6);
    await Effect.runPromise(b.session.flush());
    a.page.set("y", "from ann");
    await until("bob sees the change", () => b.page.data.get("y") === "from ann");
    check("a read-only user never writes", server.count("bob", "PUT") === before);
    check("a read-only user's edit is not on the server", server.storage(path).get("x") === "1");
    check("a read-only user cannot edit", b.statuses.at(-1)?.canEdit === false);
    server.readOnly.clear();
    await close(a);
    await close(b);
  }

  {
    const { path, a, b } = await two("damaged", { x: "1" });
    const good = server.text(path);
    const damaged = good.replace('"storage":{', '"storage":{{{');
    server.write(path, damaged);
    a.page.set("x", "edit during damage");
    await until("both see the damage", () => a.phase() === "unreadable" && b.phase() === "unreadable");
    a.page.set("x", "edit after damage");
    b.page.set("y", "edit after damage");
    await polled(ann, 5);
    await Effect.runPromise(a.session.flush());
    await Effect.runPromise(b.session.flush());
    check("a damaged block is never overwritten", server.text(path) === damaged);
    const loads = b.page.loads;
    server.write(path, encodeLiveApp(HTML, mapOf({ x: "fixed", z: "new" })));
    await until("both recover", () => a.page.data.get("z") === "new" && b.page.data.get("z") === "new");
    check("a fixed file restarts the page", b.page.loads > loads && b.phase() !== "unreadable");
    await until("ann can edit", () => a.statuses.at(-1)?.canEdit === true);
    check("edits made while damaged are not saved", !server.storage(path).has("y"));
    a.page.set("w", "after");
    await until("saves after the fix", () => server.storage(path).get("w") === "after");
    check("a fixed file saves again", true);
    await close(a);
    await close(b);
  }

  {
    const path = "/Shared/opened damaged.live";
    const damaged = encodeLiveApp(HTML, mapOf({ x: "1" })).replace('"v":1', '"v":99');
    server.write(path, damaged);
    const a = await openApp(ann, path);
    a.page.set("x", "2");
    await until("opens unreadable", () => a.phase() === "unreadable");
    await Effect.runPromise(a.session.reload());
    await polled(ann);
    check("a page opened damaged never saves", server.text(path) === damaged);
    server.write(path, encodeLiveApp(HTML, mapOf({ x: "3" })));
    await until("takes the fixed data", () => a.page.data.get("x") === "3");
    check("a page opened damaged recovers", true);
    await close(a);
  }

  {
    const { path, a, b } = await two("html", { x: "1" }, { updatesLive: false });
    const html = `${HTML}<p>new</p>`;
    server.queuedPutFaults.push("503", "503", "503");
    server.write(path, html);
    await until("the data is back", () => server.text(path).includes("cloudsync-live-app"));
    await until("both run the new page", () => a.page.html === html && b.page.html === html);
    check("a hand-changed page keeps its data after failed saves", server.storage(path).get("x") === "1");
    check("a hand-changed page keeps the new code", server.text(path).startsWith(html));
    check("a reload restores the screen state", a.page.restore !== null);
    await close(a);
    await close(b);
  }

  {
    const { path, a, b } = await two("gone", { x: "1" });
    const kept = server.files.get(path);
    assert.ok(kept);
    server.files.delete(path);
    await until("the file is missing", () => a.phase() === "missing" && b.phase() === "missing");
    a.page.set("x", "while missing");
    const gets = server.count("ann", "PUT");
    await until("ann tried to save", () => server.count("ann", "PUT") > gets);
    await polled(bob, 1);
    check("a deleted file is never made again", !server.files.has(path));
    server.write(path, kept.bytes);
    await until("the edit is saved after the restore", () => server.storage(path).get("x") === "while missing");
    await until("bob gets it", () => b.page.data.get("x") === "while missing");
    check("a restored file keeps syncing", true);
    await close(a);
    await close(b);
  }

  {
    const { path, a, b } = await two("flush", { x: "1" });
    await until("live", () => a.phase() === "live");
    a.page.set("x", "typed just now");
    await Effect.runPromise(a.session.flush());
    check("flush saves an edit the page did not report yet", server.storage(path).get("x") === "typed just now");
    let release = () => {};
    server.heldPut = new Promise((next) => {
      release = next;
    });
    a.page.set("x", "first");
    const puts = server.count("ann", "PUT");
    await until("a save is in flight", () => server.count("ann", "PUT") > puts);
    a.page.set("x", "second");
    const flushed = Effect.runPromise(a.session.flush());
    server.heldPut = null;
    release();
    await flushed;
    check("flush waits for a running save and saves the rest", server.storage(path).get("x") === "second");
    a.page.hung = true;
    const started = Date.now();
    await Effect.runPromise(a.session.flush());
    check("a hung page cannot hold up a flush", Date.now() - started < 4000);
    a.page.hung = false;
    b.page.set("x", "closing");
    await close(b);
    check("close saves the last edit", server.storage(path).get("x") === "closing");
    const polls = pollsOf(bob);
    await polled(ann, 6);
    check("a closed page stops polling", pollsOf(bob) === polls);
    await close(a);
  }

  {
    const { path, a, b } = await two("undo", { x: "old", list: '["keep"]' });
    await until("live", () => a.phase() === "live" && b.phase() === "live");
    server.queuedPutFaults.push("landed-503");
    const saves = server.saves.get("ann") ?? 0;
    a.page.set("x", "new");
    a.page.set("list", '["keep","added"]');
    await until("the save lands without an answer", () => (server.saves.get("ann") ?? 0) > saves);
    server.offline.add("ann");
    await until("bob has it", () => b.page.data.get("x") === "new");
    b.page.set("list", '["keep","added","bob"]');
    await until("bob saves on top", () => server.storage(path).get("list")?.includes("bob") === true);
    a.page.set("x", "old");
    a.page.set("list", '["keep"]');
    await until("ann is offline", () => a.phase() === "offline-changes");
    server.offline.clear();
    await until("converges", () => sameLiveStorage(a.page.data, b.page.data) && a.phase() !== "offline-changes");
    check("an undo after a lost answer is kept", server.storage(path).get("x") === "old");
    check("a delete after a lost answer is kept", server.storage(path).get("list") === '["keep","bob"]');
    await close(a);
    await close(b);
  }

  {
    const { path, a, b } = await two("focus", { x: "1" }, { updatesLive: false });
    b.page.focused = true;
    a.page.set("x", "2");
    await until("the update waits", () => b.phase() === "update-waiting");
    check("a focused field stops a reload", b.page.data.get("x") === "1");
    b.page.focused = false;
    b.session.pageIdle();
    await until("the update comes", () => b.page.data.get("x") === "2");
    const loads = b.page.loads;
    b.page.set("mine", "1");
    b.session.pageReloadRequested();
    await until("the page reloads itself", () => b.page.loads > loads);
    await until("the edit is saved", () => server.storage(path).get("mine") === "1");
    check("a page that reloads itself keeps its edits", b.page.data.get("mine") === "1");
    for (let crash = 0; crash < 3; crash++) b.session.pageCrashed();
    const restarts = b.page.loads;
    b.session.pageCrashed();
    check("a page that keeps crashing is not restarted", b.page.loads === restarts && b.phase() === "crashed");
    await close(a);
    await close(b);
  }

  for (const updatesLive of [true, false]) {
    const { path, a, b } = await two(`undo then update ${updatesLive}`, { x: "old", y: "1" }, { updatesLive });
    await until("live", () => a.phase() === "live" && b.phase() === "live");
    a.page.focused = true;
    b.page.set("y", "2");
    await until("the update waits", () => a.phase() === "update-waiting");
    server.queuedPutFaults.push("landed-offline");
    a.page.set("x", "new");
    await until("the save lands without an answer", () => server.offline.has("ann"));
    a.page.set("x", "old");
    await until("ann is offline", () => a.phase() === "offline" || a.phase() === "offline-changes");
    a.page.focused = false;
    a.session.pageIdle();
    await until("the waiting update comes", () => a.page.data.get("y") === "2");
    server.offline.clear();
    const seen = pollsOf(ann) + 6;
    await until("converges", () => pollsOf(ann) >= seen && sameLiveStorage(a.page.data, server.storage(path)));
    check(`an undo before an update is kept (live ${updatesLive})`, server.storage(path).get("x") === "old");
    await close(a);
    await close(b);
  }

  for (const updatesLive of [true, false]) {
    const { path, a, b } = await two(`slow ${updatesLive}`, { x: "1" }, { updatesLive, latencyMs: POLL_MS * 12 });
    a.page.set("x", "2");
    await until("a slow page gets the update", () => b.page.data.get("x") === "2");
    check(`a page slower than a poll gets its update (live ${updatesLive})`, server.storage(path).get("x") === "2");
    await close(a);
    await close(b);
  }

  {
    const { path, a, b } = await two("large", { x: "1" });
    await until("live", () => a.phase() === "live");
    a.page.set("big", "x".repeat(LIVE_STORAGE_MAX_BYTES));
    await until("too large", () => a.phase() === "too-large");
    await polled(ann);
    check(
      "too much data is not saved and stays visible",
      a.phase() === "too-large" && !server.storage(path).has("big"),
    );
    a.page.set("big", null);
    a.page.set("x", "small");
    await until("saves again", () => server.storage(path).get("x") === "small");
    await close(a);
    await close(b);
  }

  {
    const eve = account("bob");
    const path = "/Shared/session.live";
    server.write(path, encodeLiveApp(HTML, mapOf({ x: "1" })));
    const app = await openApp(eve, path);
    await until("live", () => app.phase() === "live");
    eve.signedIn = false;
    app.page.set("x", "signed out edit");
    await until("signed out", () => app.phase() === "signed-out");
    check("signing out keeps the edit in the page", app.page.data.get("x") === "signed out edit");
    eve.signedIn = true;
    await until("the edit is saved", () => server.storage(path).get("x") === "signed out edit");
    check("signing in again saves the edit", true);
    server.refused.add("bob");
    app.page.set("x", "refused edit");
    await until("refused", () => app.phase() === "signed-out");
    const requests = server.count("bob", "PROPFIND") + server.count("bob", "PUT");
    let statusTurns = 0;
    await until("time to poll again", () => ++statusTurns > 20);
    check(
      "a refused password is sent once",
      eve.unauthorized === 1 && server.count("bob", "PROPFIND") + server.count("bob", "PUT") === requests,
    );
    server.refused.clear();
    await close(app);
    check("a refused password keeps the edit in the page", app.page.data.get("x") === "refused edit");
  }

  {
    const { path, a, b } = await two("no etag", { x: "1" });
    server.answer = "no-etag-header";
    a.page.set("x", "a");
    b.page.set("y", "b");
    await until("both saved", () => server.storage(path).get("x") === "a" && server.storage(path).get("y") === "b");
    await until("both pages agree", () => sameLiveStorage(a.page.data, b.page.data));
    check("saves without an ETag answer lose nothing", true);
    server.answer = "truncated";
    const text = server.text(path);
    server.write(path, text.replace("Board", "Plank"));
    const gets = server.count("ann", "GET");
    await until("ann read a cut answer", () => server.count("ann", "GET") > gets + 2);
    check("a cut answer is not taken as the file", !a.page.html.includes("Plank") && a.page.data.get("y") === "b");
    server.answer = "normal";
    await until("the whole file arrives", () => a.page.html.includes("Plank") && b.page.html.includes("Plank"));
    await close(a);
    await close(b);
  }
}

interface DocState {
  added: string[];
  removed: string[];
}
const DOC = 'id="cloudsync-live-state"';
function encodeDoc(state: DocState): string {
  const json = JSON.stringify({ added: [...state.added].sort(), removed: [...state.removed].sort() });
  return `<!doctype html><body><script type="application/x-cloudsync-live" ${DOC}>${Buffer.from(json).toString("base64")}</script></body>`;
}
function decodeDoc(text: string): DocState {
  const body = /cloudsync-live-state">([^<]*)</u.exec(text)?.[1];
  if (body === undefined) return { added: [], removed: [] };
  return JSON.parse(Buffer.from(body, "base64").toString("utf8"));
}

class FakeDocPage implements LiveDocPage {
  session: LiveDocSession | null = null;
  editable = false;
  loaded: string | null = null;
  readonly #random: Random;
  readonly #latencyMs: number;
  readonly #added = new Set<string>();
  readonly #removed = new Set<string>();
  #timer: ReturnType<typeof setTimeout> | null = null;

  constructor(random: Random, latencyMs: number) {
    this.#random = random;
    this.#latencyMs = latencyMs;
  }

  load(input: { text: string; editable: boolean; title: string }): Effect.Effect<void, LivePagesError> {
    return this.#call(() => {
      this.loaded = input.text;
      this.editable = input.editable;
      if (input.text.includes(DOC)) this.#merge(input.text);
    });
  }

  remote(text: string): Effect.Effect<void, LivePagesError> {
    return this.#call(() => this.#merge(text));
  }

  serialize(): Effect.Effect<string | null, LivePagesError> {
    return this.#call(() => encodeDoc({ added: [...this.#added], removed: [...this.#removed] }));
  }

  visible(): string[] {
    return [...this.#added].filter((item) => !this.#removed.has(item)).sort();
  }

  edit(change: { add?: string; remove?: string }): void {
    if (change.add !== undefined) this.#added.add(change.add);
    if (change.remove !== undefined) this.#removed.add(change.remove);
    if (this.#timer) clearTimeout(this.#timer);
    this.#timer = setTimeout(
      () => {
        this.#timer = null;
        this.session?.pageSaved(encodeDoc({ added: [...this.#added], removed: [...this.#removed] }));
      },
      1 + this.#random() * 10,
    );
  }

  close(): void {
    if (this.#timer) clearTimeout(this.#timer);
  }

  #merge(text: string): void {
    const state = decodeDoc(text);
    for (const item of state.added) this.#added.add(item);
    for (const item of state.removed) this.#removed.add(item);
  }

  #call<A>(run: () => A): Effect.Effect<A, LivePagesError> {
    return Effect.callback<A, LivePagesError>((resume) => {
      const timer = setTimeout(() => {
        try {
          resume(Effect.succeed(run()));
        } catch (cause) {
          resume(Effect.fail(new LivePagesError({ reason: "unexpected", cause })));
        }
      }, this.#random() * this.#latencyMs);
      return Effect.sync(() => clearTimeout(timer));
    });
  }
}

interface OpenDoc {
  account: Account;
  page: FakeDocPage;
  session: LiveDocSession;
  statuses: LiveSessionStatus[];
  phase: () => LiveSessionStatus["phase"] | null;
}

async function openDoc(who: Account, path: string, random: Random = seeded(3), latencyMs = 0): Promise<OpenDoc> {
  const page = new FakeDocPage(random, latencyMs);
  const statuses: LiveSessionStatus[] = [];
  const file = await Effect.runPromise(who.dav.get(path));
  const { canEdit } = await Effect.runPromise(who.dav.head(path));
  const session = createLiveDocSession({
    dav: who.dav,
    page,
    path,
    title: "Doc",
    file,
    canEdit,
    onStatus: (status) => noteStatus(statuses, status),
    pollMs: POLL_MS,
  });
  page.session = session;
  openSessions.push(session);
  await Effect.runPromise(session.start());
  return { account: who, page, session, statuses, phase: () => statuses.at(-1)?.phase ?? null };
}

const docVisible = (path: string) => {
  const state = decodeDoc(server.text(path));
  return state.added.filter((item) => !state.removed.includes(item)).sort();
};
const sameList = (left: string[], right: string[]) => JSON.stringify(left) === JSON.stringify(right);

async function fuzzDocs(seed: number): Promise<void> {
  const random = seeded(seed + 50);
  const path = `/Shared/Doc ${seed}.live`;
  server.write(path, encodeDoc({ added: ["start"], removed: [] }));
  server.random = seeded(seed + 3000);
  server.saves.clear();
  server.faultCount = 0;
  const ann = account("ann");
  const bob = account("bob");
  const a = await openDoc(ann, path, seeded(seed + 4), 5);
  const b = await openDoc(bob, path, seeded(seed + 5), 5);
  const wanted = new Set(["start"]);
  let next = 0;
  const step = (doc: OpenDoc) => () => {
    const mine = [...wanted].find((item) => item.startsWith(doc.account.user));
    if (mine !== undefined && random() < 0.3) {
      wanted.delete(mine);
      doc.page.edit({ remove: mine });
      return;
    }
    const item = `${doc.account.user}${next++}`;
    wanted.add(item);
    doc.page.edit({ add: item });
  };
  server.faults = { latencyMs: 2 + random() * 14, rate: 0.08 + random() * 0.3 };
  let running = true;
  const network = [interruptions(ann, random, () => running), interruptions(bob, random, () => running)];
  await Promise.all([runEdits(step(a), 100, random, 14), runEdits(step(b), 100, random, 14)]);
  running = false;
  await Promise.all(network);
  server.faults = { latencyMs: 0, rate: 0 };
  const expected = [...wanted].sort();
  await until(
    `doc seed ${seed} converges with every edit`,
    () => [a.page.visible(), b.page.visible(), docVisible(path)].every((list) => sameList(list, expected)),
    20_000,
    () => `${a.phase()} ${b.phase()}`,
  );
  report.fuzz.push({
    seed,
    kind: "doc",
    edits: 200,
    saves: (server.saves.get("ann") ?? 0) + (server.saves.get("bob") ?? 0),
    refusedSaves: server.saves.get("refused") ?? 0,
    faults: server.faultCount,
    reloads: 0,
    droppedInReloadWindow: 0,
  });
  await close(a);
  await close(b);
}

async function docScenarios(): Promise<void> {
  const ann = account("ann");
  const bob = account("bob");
  const path = "/Shared/doc.live";
  server.write(path, encodeDoc({ added: ["start"], removed: [] }));
  const a = await openDoc(ann, path);
  const b = await openDoc(bob, path);
  a.page.edit({ add: "typed" });
  await until("bob gets it", () => b.page.visible().includes("typed"));
  a.page.edit({ remove: "start" });
  await until("the delete arrives", () => !b.page.visible().includes("start"));
  check("doc: edits and deletes arrive", sameList(docVisible(path), ["typed"]));

  server.offline.add("ann");
  a.page.edit({ add: "offline" });
  b.page.edit({ add: "online" });
  await until("ann is offline", () => a.phase() === "offline-changes");
  server.offline.clear();
  await until("merged", () => sameList(docVisible(path), ["offline", "online", "typed"]));
  check("doc: offline edits merge when the server is back", true);

  b.page.edit({ add: "flushed" });
  await Effect.runPromise(b.session.flush());
  check("doc: flush saves an edit the page did not report yet", docVisible(path).includes("flushed"));
  await until("ann has it", () => a.page.visible().includes("flushed"));

  const unknown = "<p>from a newer app</p>";
  server.write(path, unknown);
  await until("unknown format", () => a.phase() === "unknown-format" && b.phase() === "unknown-format");
  a.page.edit({ add: "after unknown" });
  await polled(ann, 5);
  await Effect.runPromise(a.session.flush());
  check("doc: a file of unknown format is never saved over", server.text(path) === unknown);
  server.write(path, encodeDoc({ added: ["back"], removed: [] }));
  await until("recovers", () => docVisible(path).includes("after unknown") && docVisible(path).includes("back"));
  check("doc: a known file again keeps every edit", docVisible(path).includes("typed"));

  const damaged = `<body><script ${DOC}>!!!</script></body>`;
  server.write(path, damaged);
  await until("damaged", () => a.phase() === "unreadable" && b.phase() === "unreadable");
  a.page.edit({ add: "after damage" });
  await polled(ann, 5);
  check("doc: a damaged file is never saved over", server.text(path) === damaged);
  server.write(path, encodeDoc({ added: ["fixed"], removed: [] }));
  await until("recovers from damage", () => docVisible(path).includes("after damage"));
  check("doc: a fixed file recovers", docVisible(path).includes("fixed"));
  await until("both agree", () => sameList(a.page.visible(), b.page.visible()));

  const kept = server.files.get(path);
  assert.ok(kept);
  server.files.delete(path);
  await until("missing", () => a.phase() === "missing" && b.phase() === "missing");
  a.page.edit({ add: "while missing" });
  const puts = server.count("ann", "PUT");
  await until("ann tried to save", () => server.count("ann", "PUT") > puts);
  await polled(bob, 1);
  check("doc: a deleted file is never made again", !server.files.has(path));
  server.write(path, kept.bytes);
  await until("saved after the restore", () => docVisible(path).includes("while missing"));
  await until("bob gets it", () => b.page.visible().includes("while missing"));
  check("doc: a restored file keeps syncing", true);
  b.page.edit({ add: "closing" });
  await close(b);
  check("doc: close saves the last edit", docVisible(path).includes("closing"));
  const polls = pollsOf(bob);
  await polled(ann, 6);
  check("doc: a closed page stops polling", pollsOf(bob) === polls);
  ann.signedIn = false;
  a.page.edit({ add: "signed out" });
  await until("doc signed out", () => a.phase() === "signed-out");
  ann.signedIn = true;
  await until("saved after sign-in", () => docVisible(path).includes("signed out"));
  check("doc: signing in again saves the edit", true);
  await close(a);

  server.readOnly.add("bob");
  const reader = await openDoc(bob, path);
  const before = server.count("bob", "PUT");
  check("doc: a read-only page is not editable", !reader.page.editable && reader.phase() === "read-only");
  reader.page.edit({ add: "not allowed" });
  await polled(bob, 5);
  await Effect.runPromise(reader.session.flush());
  check("doc: a read-only user never writes", server.count("bob", "PUT") === before);
  server.readOnly.clear();
  await close(reader);

  server.write("/Shared/unknown.live", unknown);
  const opened = await openDoc(ann, "/Shared/unknown.live");
  check("doc: unknown format opens read only", opened.phase() === "unknown-format" && !opened.page.editable);
  opened.page.edit({ add: "not allowed" });
  await polled(ann, 5);
  await Effect.runPromise(opened.session.flush());
  check("doc: unknown format opened is never saved", server.text("/Shared/unknown.live") === unknown);
  await close(opened);

  server.write("/Shared/empty.live", "");
  const empty = await openDoc(ann, "/Shared/empty.live");
  empty.page.edit({ add: "first" });
  await until("an empty doc saves", () => docVisible("/Shared/empty.live").includes("first"));
  check("doc: an empty file becomes a doc", true);
  await close(empty);
}

async function davChecks(): Promise<void> {
  const ann = account("ann");
  const odd = "/Ünï cödé/100% #1 & ?'()*!+ [x].live";
  server.write(odd, encodeLiveApp(HTML, mapOf({ x: "1" })));
  const file = await Effect.runPromise(ann.dav.get(odd));
  check("reads a path with special characters", decodeLiveText(file.bytes) === server.text(odd));
  check("uses the clean ETag", file.etag === server.files.get(odd)?.etag);
  check(
    "a save without an ETag only creates",
    (await failureOf(ann.dav.put(odd, "x", null))).reason === "precondition",
  );
  check(
    "a save with an old ETag is refused",
    (await failureOf(ann.dav.put(odd, "x", "old"))).reason === "precondition",
  );
  check("an empty ETag never overwrites", (await failureOf(ann.dav.put(odd, "x", '""'))).reason === "precondition");
  const bad = [
    "relative.live",
    "/a/../b.live",
    "/a/./b.live",
    "/a//b.live",
    "/nul\0.live",
    "/a.txt",
    "/.live",
    "/\ud800.live",
  ];
  const requests = server.count("ann", "GET") + server.count("ann", "PUT");
  for (const path of bad) {
    assert.equal((await failureOf(ann.dav.get(path))).reason, "unexpected", path);
    assert.equal((await failureOf(ann.dav.put(path, "x", "e"))).reason, "unexpected", path);
  }
  check("refuses unsafe paths", server.count("ann", "GET") + server.count("ann", "PUT") === requests);
  check("reports a missing file", (await failureOf(ann.dav.get("/none.live"))).reason === "not-found");
  check("reports a missing file on a check", (await failureOf(ann.dav.head("/none.live"))).reason === "not-found");

  server.answer = "no-etag-header";
  const tagged = await Effect.runPromise(ann.dav.get(odd));
  check("a read without an ETag takes the one from the check", tagged.etag === server.files.get(odd)?.etag);
  check(
    "a save without an ETag answer reports none",
    (await Effect.runPromise(ann.dav.put(odd, "new", tagged.etag))) === "",
  );
  server.answer = "truncated";
  check("a cut answer is a failure", (await failureOf(ann.dav.get(odd))).reason === "unreachable");
  server.answer = "huge";
  check("a huge answer is refused", (await failureOf(ann.dav.get(odd))).reason === "too-large");
  server.answer = "normal";

  const stolen: string[] = [];
  const other = createServer((request, response) => {
    stolen.push(String(request.headers.authorization));
    response.end("stolen");
  });
  server.redirectTo = `${await listen(other)}/elsewhere`;
  server.answer = "redirect";
  const refusals = [
    await failureOf(ann.dav.get(odd)),
    await failureOf(ann.dav.head(odd)),
    await failureOf(ann.dav.put(odd, "x", "e")),
    await failureOf(ann.dav.search()),
  ];
  other.closeAllConnections();
  other.close();
  server.answer = "normal";
  check("redirects are refused", refusals.every((error) => error.reason === "unreachable") && stolen.length === 0);

  const wrong = account("ann", "wrong-password");
  check("a wrong password is refused", (await failureOf(wrong.dav.get(odd))).reason === "unauthorized");
  check(
    "a wrong password is reported once",
    (await failureOf(wrong.dav.search())).reason === "unauthorized" && wrong.unauthorized === 1,
  );
  wrong.signedIn = false;
  check("signed out sends nothing", (await failureOf(wrong.dav.search())).reason === "signed-out");

  for (let index = 0; index < 1203; index++)
    server.write(`/Many/${index % 7}/Page ${index}.live`, "x", index % 2 ? "ann" : "bob");
  server.searches.length = 0;
  const all = await Effect.runPromise(ann.dav.search());
  const expected = [...server.files.keys()].filter((path) => path.endsWith(".live")).sort();
  check("lists more than 500 pages", all.complete && sameList(all.pages.map((page) => page.path).sort(), expected));
  check("asks page by page", sameList(server.searches.map(String), ["0", "500", "1000"]));
  const mine = all.pages.find((page) => page.path === "/Many/1/Page 1.live");
  const theirs = all.pages.find((page) => page.path === "/Many/0/Page 0.live");
  check(
    "knows the owner and the permission",
    mine?.mine === true && mine.canEdit && theirs?.mine === false && !theirs.canEdit,
  );
  check("knows the name", theirs?.name === "Page 0" && theirs.ownerName === "bob & co");
  server.ignoreFirstResult = true;
  const partial = await Effect.runPromise(ann.dav.search());
  check("a server that ignores the offset gives an incomplete list", !partial.complete && partial.pages.length === 500);
  server.ignoreFirstResult = false;
  for (const path of server.files.keys()) if (path.startsWith("/Many/")) server.files.delete(path);
  const few = await Effect.runPromise(ann.dav.search());
  check("a short list is complete", few.complete && few.pages.length === server.files.size);
}

function xmlChecks(): void {
  const parse = (text: string) => parseMultistatus(new TextEncoder().encode(text));
  const wrap = (inner: string) =>
    `<x:multistatus xmlns:x="DAV:" xmlns:o="http://owncloud.org/ns">${inner}</x:multistatus>`;
  const entry = parse(
    wrap(
      '<!-- c --><x:response><x:href>/a&amp;&#x41;</x:href><x:propstat><x:prop><x:getetag><![CDATA["<1>"]]></x:getetag>' +
        '<fileid xmlns="http://owncloud.org/ns">7</fileid><x:fileid>wrong</x:fileid></x:prop><x:status>HTTP/1.1 200 OK</x:status></x:propstat>' +
        "<x:propstat><x:prop><o:permissions>W</o:permissions></x:prop><x:status>HTTP/1.1 404 Not Found</x:status></x:propstat></x:response>",
    ),
  )[0];
  check(
    "XML: namespaces, entities, CDATA and failed properties",
    entry?.href === "/a&A" &&
      entry.prop("DAV:", "getetag") === '"<1>"' &&
      entry.prop("http://owncloud.org/ns", "fileid") === "7" &&
      entry.prop("http://owncloud.org/ns", "permissions") === "",
  );
  const bad = [
    "",
    "<a/>",
    `<!DOCTYPE x [<!ENTITY e SYSTEM "file:///etc/passwd">]>${wrap("")}`,
    wrap("<x:response><x:href>&e;</x:href></x:response>"),
    wrap("<x:response><x:href>/a</x:response></x:href>"),
    wrap("<x:response><x:href>&#0;</x:href></x:response>"),
    wrap("<y:response/>"),
    wrap("<x:response a='1' a='2'><x:href>/a</x:href></x:response>"),
    wrap("<x:response/>"),
    `${wrap("")}<x/>`,
    wrap("").slice(0, -3),
    wrap("<x:a>".repeat(100) + "</x:a>".repeat(100)),
  ];
  for (const text of bad) assert.throws(() => parse(text), Error, text.slice(0, 80));
  check("XML: malformed, DTD and external entities are refused", true);
}

const started = Date.now();
try {
  await server.start();
  xmlChecks();
  await davChecks();
  await appScenarios();
  await docScenarios();
  for (let round = 0; round < ROUNDS; round++) {
    await fuzzApps(SEED * 100 + round);
    await fuzzDocs(SEED * 100 + round);
  }
  check("no lost update and convergence under faults", report.fuzz.length === ROUNDS * 2);
  check("every save had a precondition", server.violations.length === 0);
  check("the password is in no error and no status", leaks.length === 0);
  report.passed = true;
} catch (error) {
  report.failure = error instanceof Error ? (error.stack ?? error.message) : String(error);
  process.exitCode = 1;
} finally {
  for (const session of openSessions) await Effect.runPromise(session.dispose());
  server.stop();
  mkdirSync(OUT, { recursive: true });
  const text = `${JSON.stringify({ ...report, violations: server.violations, durationMs: Date.now() - started }, null, 2)}\n`;
  writeFileSync(resolve(OUT, "report.json"), text);
  process.stdout.write(text);
}
