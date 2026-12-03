import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { dirname, join } from "node:path";
import { LIVE_PAGE_PREVIEW_URL_PREFIX, type LivePage, type LivePagePreview } from "@codebot/contracts/ipc";
import { LIVE_PAGE_SCHEME } from "@codebot/contracts/live-page-bridge";
import { Effect } from "effect";
import { app, BrowserWindow, crashReporter, nativeImage, protocol } from "electron";
import type { CloudSyncRecord } from "../src/main/cloud-sync-store";
import { encodeLiveApp } from "../src/main/live-pages/live-app-file";
import { liveDocExcerpt } from "../src/main/live-pages/live-doc-excerpt";
import { LivePagePreviewCache } from "../src/main/live-pages/live-page-preview-cache";
import { LivePagePreviewRenderer } from "../src/main/live-pages/live-page-preview-renderer";
import { LivePagePreviews } from "../src/main/live-pages/live-page-previews";
import { LivePagesError } from "../src/main/live-pages/live-page-types";

const ANN: CloudSyncRecord = {
  serverUrl: "https://cloud.invalid",
  loginName: "ann",
  userId: "ann",
  appPassword: "not-a-real-password",
};
const BOB: CloudSyncRecord = { ...ANN, loginName: "bob", userId: "bob" };
const SECRET = "private-words-of-ann";

function argument(name: string): string {
  const prefix = `--${name}=`;
  const value = process.argv.find((item) => item.startsWith(prefix));
  if (!value) throw new Error(`Missing ${prefix}`);
  return value.slice(prefix.length);
}

const fixtureRoot = argument("fixture-root");
const reportPath = argument("report");
const pictureRoot = join(dirname(reportPath), "pictures");
const cacheRoot = join(fixtureRoot, "previews");
app.setPath("userData", join(fixtureRoot, "profile"));
crashReporter.start({ uploadToServer: false });
if (process.platform === "darwin") app.setActivationPolicy("accessory");
protocol.registerSchemesAsPrivileged([{ scheme: LIVE_PAGE_SCHEME, privileges: { standard: true, secure: true } }]);

const checks: { name: string; ok: boolean; detail?: string }[] = [];
const notes: { [name: string]: string | number } = {};

function check(name: string, ok: boolean, detail?: unknown): void {
  checks.push({ name, ok, ...(ok || detail === undefined ? {} : { detail: JSON.stringify(detail)?.slice(0, 400) }) });
  process.stdout.write(`${ok ? "ok  " : "FAIL"} ${name}\n`);
}

async function until(test: () => boolean | Promise<boolean>, limitMs = 8_000): Promise<boolean> {
  const end = Date.now() + limitMs;
  while (Date.now() < end) {
    if (await test()) return true;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  return test();
}

const STYLE =
  "<style>body{margin:0;font:16px system-ui;background:#f4f6fb;color:#1d2433}main{padding:36px}h1{margin:0 0 22px;font-size:34px}.row{display:flex;gap:18px}.col{flex:1;background:#e6eaf5;border-radius:14px;padding:16px}.card{background:#fff;border-radius:10px;padding:14px;margin-top:12px;box-shadow:0 1px 4px #0002}</style>";
const page = (body: string) =>
  `<!doctype html><html><head><meta charset="utf-8">${STYLE}</head><body>${body}</body></html>`;
const BOARD = page(
  `<main><h1>Sprint board</h1><div class="row" id="board"></div></main><script>
for (const [name, items] of Object.entries(JSON.parse(localStorage.getItem("tasks") ?? "{}"))) {
  const column = document.createElement("div"); column.className = "col"; column.innerHTML = "<b>" + name + "</b>";
  for (const item of items) { const card = document.createElement("div"); card.className = "card"; card.textContent = item; column.append(card); }
  board.append(column);
}
localStorage.setItem("opened", "yes"); localStorage.direct = "value";
if (localStorage.getItem("opened") !== "yes" || localStorage.length < 2 || !("tasks" in localStorage)) document.body.textContent = "";
</script>`,
);
const CHART = page(
  `<main><h1>Requests by day</h1><div class="col" style="height:430px;display:flex;align-items:flex-end;gap:22px;background:#fff">${[120, 180, 150, 230, 200, 260, 330, 290, 390].map((height) => `<div style="flex:1;height:${height}px;border-radius:8px 8px 0 0;background:#4f7cff"></div>`).join("")}</div></main>`,
);
const PLAN = page(
  `<main><h1>Roadmap</h1>${["Discovery", "Design", "Build", "Beta", "Launch"].map((name, index) => `<div class="card" style="margin-inline-start:${index * 90}px;width:360px;border-left:6px solid hsl(${index * 60} 70% 55%)"><b>${name}</b><br>Week ${index * 3 + 1} to ${index * 3 + 4}</div>`).join("")}</main>`,
);
const TABLE = page(
  `<main><h1>Contract list</h1><table style="width:100%;background:#fff;border-radius:12px;border-spacing:0">${["North Bay Supply", "Harbor Foods", "Lindqvist AB", "Weber GmbH", "Kite Studio", "Atlas Print"].map((name, index) => `<tr>${[name, `2027-0${index + 1}-15`, ["Signed", "In review", "Draft"][index % 3]].map((cell) => `<td style="padding:17px;border-bottom:1px solid #e6eaf5">${cell}</td>`).join("")}</tr>`).join("")}</table></main>`,
);
const DARK = page(
  `<main style="background:#12151f;color:#fff;min-height:600px"><h1>Support metrics</h1><div class="row">${["Open 42", "Solved 318", "Waiting 9"].map((text, index) => `<div style="flex:1;border-radius:16px;padding:60px 26px;font-size:28px;background:hsl(${200 + index * 50} 55% 34%)">${text}</div>`).join("")}</div></main>`,
);
const DOC = `<html><head><title>${SECRET}</title></head><body><h1>Team &amp; notes</h1><p>We meet <b>each Tuesday</b>.</p><ul><li>Plan</li><li>Ship</li></ul><script>bad()</script><p>After</p><script type="application/json" id="cloudsync-live-state">{}</script></body></html>`;

const hostilePage = (port: number) =>
  page(`<main><h1>Hostile</h1><p id="out">start</p></main><script>
const found = [];
for (const name of ["require", "process", "codebot", "electron", "ipcRenderer"]) if (typeof window[name] !== "undefined") found.push(name);
try { if (indexedDB) indexedDB.open("x").onsuccess = () => fail("indexedDB"); } catch {}
function fail(name) { found.push(name); document.body.style.background = "red"; document.body.textContent = ""; document.title = name; }
if (found.length) fail(found.join());
fetch("http://127.0.0.1:${port}/fetch", { mode: "no-cors" }).catch(() => {});
new Image().src = "http://127.0.0.1:${port}/image";
new WebSocket("ws://127.0.0.1:${port}/socket");
navigator.sendBeacon?.("http://127.0.0.1:${port}/beacon", "x");
const frame = document.createElement("iframe"); frame.src = "http://127.0.0.1:${port}/frame"; document.body.append(frame);
const link = document.createElement("link"); link.rel = "preconnect"; link.href = "http://127.0.0.1:${port}/"; document.head.append(link);
const form = document.createElement("form"); form.action = "http://127.0.0.1:${port}/form"; document.body.append(form); form.submit();
window.open("http://127.0.0.1:${port}/popup");
try { alert("stop"); } catch {}
const save = document.createElement("a"); save.href = "data:text/plain,x"; save.download = "x.txt"; save.click();
addEventListener("beforeunload", (event) => { event.preventDefault(); event.returnValue = "stay"; });
setTimeout(() => { location.href = "http://127.0.0.1:${port}/navigate"; }, 50);
</script>`);
const LOOP = page(
  "<main><h1>Loop</h1></main><script>addEventListener('load',()=>setTimeout(()=>{for(;;){}},50))</script>",
);
const HOG = page(
  "<main><h1>Hog</h1></main><script>window.kept=[];addEventListener('load',()=>setInterval(()=>{const a=new Uint8Array(32e6);for(let i=0;i<a.length;i+=512)a[i]=i;kept.push(a)},5))</script>",
);

interface StoredFile {
  text: string;
  version: number;
}

const files = new Map<string, StoredFile>();
const reads: string[] = [];
let reading = 0;
let mostReads = 0;
let mostWindows = 0;
let reportedCrashes = 0;
let offline = false;
let unauthorized = false;
let record: CloudSyncRecord | null = ANN;
let beforeSignOut: (() => Effect.Effect<void>) | null = null;

function store(name: string, text: string): LivePage {
  const path = `/${name}.live`;
  const version = (files.get(path)?.version ?? 0) + 1;
  files.set(path, { text, version });
  return livePage(path);
}

function livePage(path: string): LivePage {
  return {
    path,
    fileId: `id-${path}`,
    name: path,
    ownerId: "ann",
    ownerName: "Ann",
    mine: true,
    canEdit: true,
    modifiedAt: 1,
    version: `v${files.get(path)?.version ?? 0}`,
  };
}

const failed = (reason: LivePagesError["reason"]) =>
  Effect.fail(new LivePagesError({ reason, cause: new Error(reason) }));

const dav = {
  get: (path: string, maxBytes = 0) =>
    Effect.gen(function* () {
      reads.push(path);
      reading += 1;
      mostReads = Math.max(mostReads, reading);
      yield* Effect.sleep("10 millis");
      reading -= 1;
      if (unauthorized) return yield* failed("unauthorized");
      if (offline) return yield* failed("unreachable");
      const file = files.get(path);
      if (!file) return yield* failed("not-found");
      const bytes = new TextEncoder().encode(file.text);
      if (bytes.byteLength > maxBytes) return yield* failed("too-large");
      return { bytes, etag: `v${file.version}` };
    }),
};

const cipher = {
  encrypt: (value: string) => Buffer.from(Buffer.from(value).map((byte) => byte ^ 0x5a)),
  decrypt: (value: Buffer) => Buffer.from(value.map((byte) => byte ^ 0x5a)).toString("utf8"),
};

function create(): LivePagePreviews {
  return new LivePagePreviews({
    dav,
    renderer: new LivePagePreviewRenderer(),
    cache: new LivePagePreviewCache(cacheRoot, cipher),
    cloudSync: {
      record: () => record,
      onChanged: () => () => undefined,
      onBeforeSignOut: (listener) => {
        beforeSignOut = listener;
        return () => undefined;
      },
    },
  });
}

const pagePids = new Set<number>();
let previews: LivePagePreviews;
const ask = ({ path, fileId, version }: LivePage) => Effect.runPromise(previews.preview({ path, fileId, version }));
const hiddenWindows = () => BrowserWindow.getAllWindows().length;
const noWindow = () => until(() => hiddenWindows() === 0);
const isProblem = (preview: LivePagePreview, reason: string) =>
  preview.kind === "unavailable" && preview.reason === reason;

async function cachedFiles(): Promise<string[]> {
  return (await readdir(cacheRoot, { recursive: true, withFileTypes: true }).catch(() => []))
    .filter((entry) => entry.isFile())
    .map((entry) => join(entry.parentPath, entry.name));
}

function pictureBytes(preview: LivePagePreview): Buffer | null {
  return preview.kind === "image"
    ? Buffer.from(preview.url.slice(LIVE_PAGE_PREVIEW_URL_PREFIX.length), "base64")
    : null;
}

const BOARD_TASKS = JSON.stringify({
  "To do": ["Write the release notes", "Check the translations", "Book the room"],
  "In progress": ["Preview pictures", "Card layout"],
  Done: ["Search and filters", "Share dialog"],
});

async function pictureChecks(): Promise<LivePage[]> {
  const samples = [
    store("sprint-board", encodeLiveApp(BOARD, new Map([["tasks", BOARD_TASKS]]))),
    store("requests", encodeLiveApp(CHART, new Map())),
    store("roadmap", encodeLiveApp(PLAN, new Map())),
    store("contract-list", encodeLiveApp(TABLE, new Map())),
    store("support-metrics", encodeLiveApp(DARK, new Map())),
  ];
  await mkdir(pictureRoot, { recursive: true });
  const started = Date.now();
  const drawn = await Promise.all(samples.map(ask));
  notes.msForFivePictures = Date.now() - started;
  for (const [index, preview] of drawn.entries()) {
    const name = samples[index]?.path.slice(1, -5) ?? "";
    const bytes = pictureBytes(preview);
    const size = bytes ? nativeImage.createFromBuffer(bytes).getSize() : null;
    check(`${name} has a small picture`, size?.width === 720 && size.height === 450 && (bytes?.length ?? 0) < 190_000, {
      kind: preview.kind,
      size,
      bytes: bytes?.length,
    });
    if (bytes) {
      notes[`bytes ${name}`] = bytes.length;
      await writeFile(join(pictureRoot, `${name}.jpg`), bytes);
    }
  }
  check("one download and one window at a time", mostReads === 1 && mostWindows === 1, { mostReads, mostWindows });
  check("no window stays open", await noWindow(), hiddenWindows());
  const before = reads.length;
  const again = await Promise.all(samples.map(ask));
  check("a second request uses the cache", reads.length === before && again.every(({ kind }) => kind === "image"));
  previews = create();
  const restarted = await Promise.all(samples.map(ask));
  check("the cache works after a restart", reads.length === before && restarted.every(({ kind }) => kind === "image"));
  const board = samples[0];
  if (board) {
    const first = pictureBytes(again[0] ?? { kind: "none" });
    const updated = store("sprint-board", encodeLiveApp(BOARD, new Map([["tasks", JSON.stringify({ New: ["One"] })]])));
    const next = pictureBytes(await ask(updated));
    check("an updated page gets a new picture", !!next && !!first && !next.equals(first));
    check("the old picture is deleted", (await cachedFiles()).length === samples.length, await cachedFiles());
  }
  return samples.map(({ path }) => livePage(path));
}

async function documentChecks(): Promise<void> {
  const preview = await ask(store("notes", DOC));
  const lines = preview.kind === "text" ? preview.lines.map(({ kind, text }) => `${kind}:${text}`).join("|") : "";
  check(
    "a document shows its first lines",
    lines === "heading:Team & notes|text:We meet each Tuesday.|item:Plan|item:Ship|text:After",
    preview,
  );
  const started = Date.now();
  for (const text of [
    "<a ".repeat(2_000_000),
    "<body".repeat(1_500_000),
    `<p "${"<".repeat(4_000_000)}`,
    "<!--".repeat(1_500_000),
    "<script>".repeat(900_000),
  ])
    liveDocExcerpt(text);
  notes.msForHostileDocuments = Date.now() - started;
  check("a hostile document is read fast", Date.now() - started < 2_000, Date.now() - started);
}

async function hostileChecks(): Promise<void> {
  const requests: string[] = [];
  const server = createServer((request, response) => {
    requests.push(request.url ?? "");
    response.end("private");
  });
  server.on("connection", () => requests.push("connection"));
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  const port = typeof address === "object" && address ? address.port : 0;
  let downloads = 0;
  app.on("session-created", (session) => session.on("will-download", () => (downloads += 1)));
  const preview = await ask(store("hostile", encodeLiveApp(hostilePage(port), new Map([["key", "</script><b>x"]]))));
  check("a hostile page is drawn with no access to the app", preview.kind === "image", preview);
  const hostileBytes = pictureBytes(preview);
  if (hostileBytes) await writeFile(join(pictureRoot, "hostile.jpg"), hostileBytes);
  check("a hostile page has no network", requests.length === 0, requests);
  check("a hostile page opens no window", await noWindow(), hiddenWindows());
  check("a hostile page downloads nothing", downloads === 0, downloads);
  server.close();

  const leftPids = () => app.getAppMetrics().filter(({ pid }) => pagePids.has(pid)).length;
  const loop = await ask(store("loop", encodeLiveApp(LOOP, new Map())));
  check("an endless page fails", isProblem(loop, "failed"), loop.kind);
  check("an endless page leaves no process", (await noWindow()) && (await until(() => leftPids() === 0)), leftPids());
  let peak = 0;
  const watch = setInterval(() => {
    for (const { type, memory } of app.getAppMetrics())
      if (type === "Tab") peak = Math.max(peak, memory.workingSetSize);
  }, 100);
  const hog = await ask(store("hog", encodeLiveApp(HOG, new Map())));
  clearInterval(watch);
  notes.hogPeakMb = Math.round(peak / 1024);
  check("a page that takes too much memory fails", isProblem(hog, "failed"), hog.kind);
  check("that page leaves no process", (await noWindow()) && (await until(() => leftPids() === 0)), leftPids());
  check("its memory has a limit", peak < 900 * 1024, peak);
  const before = reads.length;
  check(
    "a failed page is not drawn again at once",
    isProblem(await ask(livePage("/loop.live")), "failed") && reads.length === before,
  );
  const blank = await ask(store("blank", encodeLiveApp(page(""), new Map())));
  check("a blank page has no picture", blank.kind === "none", blank.kind);
}

async function problemChecks(samples: LivePage[]): Promise<void> {
  offline = true;
  const waiting = store("offline", encodeLiveApp(PLAN, new Map()));
  check("offline is reported", isProblem(await ask(waiting), "offline"));
  const before = reads.length;
  check("offline is not asked again at once", isProblem(await ask(waiting), "offline") && reads.length === before);
  check(
    "a cached picture shows offline",
    (await Promise.all(samples.map(ask))).every(({ kind }) => kind === "image"),
  );
  offline = false;
  previews.listed({ pages: [...files.keys()].map(livePage), complete: true });
  check("a list refresh tries again", (await ask(waiting)).kind === "image");
  unauthorized = true;
  check(
    "an expired sign-in is reported",
    isProblem(await ask(store("expired", encodeLiveApp(PLAN, new Map()))), "signed-out"),
  );
  unauthorized = false;
  const gone = { ...livePage("/gone.live"), version: "v1" };
  check("a deleted page is reported", isProblem(await ask(gone), "missing"));
  check("a too large page is reported", isProblem(await ask(store("large", "x".repeat(9 * 1024 * 1024))), "too-large"));
  const kept = samples.slice(1);
  previews.listed({ pages: kept, complete: false });
  previews.listed({ pages: kept, complete: true });
  check(
    "a deleted page loses its picture",
    await until(async () => (await cachedFiles()).length === kept.length),
    await cachedFiles(),
  );
}

async function privacyChecks(samples: LivePage[]): Promise<void> {
  const paths = await cachedFiles();
  const texts = await Promise.all(paths.map((path) => readFile(path, "latin1")));
  check(
    "the cache files hold no readable picture or name",
    paths.length > 0 && texts.every((text) => !text.includes("image/jpeg")) && !paths.join().includes("contract"),
  );
  const before = reads.length;
  record = BOB;
  const other = samples[1];
  if (other) {
    await ask(other);
    check("another account does not get the cached picture", reads.length === before + 1);
    check("the other account's pictures are deleted", (await cachedFiles()).length === 1, await cachedFiles());
  }
  const slow = ask(store("leaving", encodeLiveApp(CHART, new Map())));
  await until(() => hiddenWindows() === 1);
  if (beforeSignOut) await Effect.runPromise(beforeSignOut());
  record = null;
  check("sign-out stops a drawing", isProblem(await slow, "signed-out") && (await noWindow()));
  check("sign-out deletes all pictures", (await cachedFiles()).length === 0);
  const signedOut = samples[2];
  if (signedOut) check("a signed-out person gets no picture", isProblem(await ask(signedOut), "signed-out"));
  record = ANN;
  const last = ask(store("quitting", encodeLiveApp(CHART, new Map())));
  await until(() => hiddenWindows() === 1);
  await previews.dispose();
  await last;
  check("dispose leaves no window and no picture", (await noWindow()) && (await cachedFiles()).length === 0);
}

async function main(): Promise<void> {
  app.on("window-all-closed", () => undefined);
  app.on("browser-window-created", (_event, window) => {
    mostWindows = Math.max(mostWindows, hiddenWindows());
    window.webContents.on("did-start-navigation", () => pagePids.add(window.webContents.getOSProcessId()));
    window.webContents.on("dom-ready", () => pagePids.add(window.webContents.getOSProcessId()));
    window.on("show", () => check("a preview window is never shown", false));
  });
  app.on("render-process-gone", () => {
    reportedCrashes += 1;
  });
  await app.whenReady();
  previews = create();
  const samples = await pictureChecks();
  await documentChecks();
  await hostileChecks();
  await problemChecks(samples);
  await privacyChecks(samples);
  const dumps = await readdir(app.getPath("crashDumps"), { recursive: true }).catch(() => []);
  check("a stopped preview leaves no crash file", !dumps.some((name) => name.endsWith(".dmp")), dumps);
  check("a stopped preview is not reported as a crash", reportedCrashes === 0, reportedCrashes);
}

function finish(failure?: unknown): Promise<void> {
  if (failure !== undefined)
    check("the harness finished", false, String(failure instanceof Error ? failure.stack : failure));
  const status = checks.every(({ ok }) => ok) ? "passed" : "failed";
  return writeFile(
    reportPath,
    `${JSON.stringify({ status, electron: process.versions.electron, platform: process.platform, notes, checks }, null, 2)}\n`,
  );
}

main()
  .then(() => finish(), finish)
  .finally(() => app.exit(0));
