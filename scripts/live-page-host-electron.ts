import { readFile, writeFile } from "node:fs/promises";
import { createServer, type IncomingMessage } from "node:http";
import { join } from "node:path";
import type { LivePageState } from "@codebot/contracts/ipc";
import { LIVE_PAGE_SCHEME } from "@codebot/contracts/live-page-bridge";
import { Effect } from "effect";
import { app, BrowserWindow, dialog, net, protocol, session, type WebContents, webContents } from "electron";
import type { CloudSyncRecord } from "../src/main/cloud-sync-store";
import { encodeLiveApp, isLiveDoc, parseLiveApp } from "../src/main/live-pages/live-app-file";
import { LivePageHost } from "../src/main/live-pages/live-page-host";
import { LivePageLocalKeysFile } from "../src/main/live-pages/live-page-local-keys";
import { type LivePagesDav, LivePagesError } from "../src/main/live-pages/live-page-types";
import { LivePagesService } from "../src/main/live-pages/live-pages-service";

const RECORD: CloudSyncRecord = {
  serverUrl: "https://cloud.invalid",
  loginName: "person",
  userId: "person",
  appPassword: "not-a-real-password",
};
const BOUNDS = { x: 0, y: 0, width: 600, height: 400 };
const PROTO = "__proto__";

interface Check {
  name: string;
  ok: boolean;
  detail?: string;
}

const checks: Check[] = [];
const notes: { [name: string]: string } = {};

function argument(name: string): string {
  const prefix = `--${name}=`;
  const value = process.argv.find((item) => item.startsWith(prefix));
  if (!value) throw new Error(`Missing ${prefix}`);
  return value.slice(prefix.length);
}

const fixtureRoot = argument("fixture-root");
app.setPath("userData", join(fixtureRoot, "profile"));
if (process.platform === "darwin") app.setActivationPolicy("accessory");
app.commandLine.appendSwitch("disable-backgrounding-occluded-windows");
app.commandLine.appendSwitch("disable-features", "MacWebContentsOcclusion");
protocol.registerSchemesAsPrivileged([
  { scheme: LIVE_PAGE_SCHEME, privileges: { standard: true, secure: true } },
  { scheme: "codebot-app", privileges: { standard: true, secure: true, supportFetchAPI: true } },
  {
    scheme: "codebot-attachment",
    privileges: { standard: true, secure: true, supportFetchAPI: true, corsEnabled: true },
  },
]);

function check(name: string, ok: boolean, detail?: unknown): void {
  checks.push({ name, ok, ...(ok || detail === undefined ? {} : { detail: JSON.stringify(detail)?.slice(0, 600) }) });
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

const settle = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

interface StoredFile {
  text: string;
  version: number;
  canEdit: boolean;
  puts: number;
}

const files = new Map<string, StoredFile>();
const etag = (file: StoredFile) => `v${file.version}`;

function store(path: string, text: string, canEdit = true): StoredFile {
  const file = files.get(path) ?? { text: "", version: 0, canEdit, puts: 0 };
  file.text = text;
  file.version += 1;
  file.canEdit = canEdit;
  files.set(path, file);
  return file;
}

function stored(path: string): Effect.Effect<StoredFile, LivePagesError> {
  const file = files.get(path);
  return file
    ? Effect.succeed(file)
    : Effect.fail(new LivePagesError({ reason: "not-found", cause: new Error("Missing.") }));
}

const dav: LivePagesDav = {
  search: () => Effect.succeed({ pages: [], complete: true }),
  get: (path) => Effect.map(stored(path), (file) => ({ bytes: new TextEncoder().encode(file.text), etag: etag(file) })),
  head: (path) => Effect.map(stored(path), (file) => ({ etag: etag(file), canEdit: file.canEdit })),
  put: (path, text, ifMatch) =>
    Effect.flatMap(stored(path), (file) => {
      if (ifMatch !== etag(file))
        return Effect.fail(new LivePagesError({ reason: "precondition", cause: new Error("Changed.") }));
      file.puts += 1;
      store(path, text, file.canEdit);
      return Effect.succeed(etag(file));
    }),
};

function savedData(path: string): ReadonlyMap<string, string> {
  const contents = parseLiveApp(files.get(path)?.text ?? "");
  return contents.kind === "app" ? contents.storage : new Map();
}

function changeRemotely(path: string, key: string, value: string): void {
  const contents = parseLiveApp(files.get(path)?.text ?? "");
  if (contents.kind !== "app") throw new Error("The fixture is not an app.");
  store(path, encodeLiveApp(contents.html, new Map(contents.storage).set(key, value)));
}

const opened: string[] = [];
const states: LivePageState[] = [];
let beforeSignOut: (() => Effect.Effect<void>) | null = null;
let record: CloudSyncRecord | null = RECORD;

function pageContents(): WebContents | null {
  return (
    webContents.getAllWebContents().findLast((contents) => contents.getURL().startsWith(`${LIVE_PAGE_SCHEME}:`)) ?? null
  );
}

async function ask(code: string): Promise<string> {
  const contents = pageContents();
  if (!contents) return "no page";
  try {
    return String(await contents.executeJavaScript(code));
  } catch (error) {
    return `error ${String(error)}`;
  }
}

async function click(x: number, y: number): Promise<void> {
  const contents = pageContents();
  contents?.sendInputEvent({ type: "mouseDown", x, y, button: "left", clickCount: 1 });
  contents?.sendInputEvent({ type: "mouseUp", x, y, button: "left", clickCount: 1 });
  await settle(400);
}

const APP_HTML = `<!doctype html><html><head><meta name="cloudsync-local-keys" content="mine">
<script>window.boot=localStorage.getItem('greeting');window.bootKeys=Object.keys(localStorage).sort().join();window.loadId=Math.random();
window.events=[];addEventListener('storage',e=>events.push(e.key+'='+e.newValue));</script></head>
<body style="margin:0"><a id="out" style="position:absolute;left:0;top:0;width:100px;height:40px;background:#ccc" href="https://example.com/clicked">out</a>
<div id="pop" style="position:absolute;left:120px;top:0;width:100px;height:40px;background:#cdc" onclick="window.popResult=String(window.open('https://example.com/popup'))">pop</div>
<div id="jump" style="position:absolute;left:240px;top:0;width:100px;height:40px;background:#dcc" onclick="location.href='https://example.com/script'">jump</div></body></html>`;

const RELOAD_HTML = `<!doctype html><html><head><script>window.loadId=Math.random();window.score=localStorage.getItem('score');</script></head>
<body style="margin:0"><input id="filter" style="position:absolute;left:0;top:0;width:200px;height:30px"><div style="height:4000px">tall</div>
<script>addEventListener('beforeunload',e=>{e.preventDefault();e.returnValue='stay'})</script></body></html>`;

async function appChecks(service: LivePagesService, localFile: string): Promise<void> {
  const path = "/app.live";
  store(
    path,
    encodeLiveApp(
      APP_HTML,
      new Map([
        ["greeting", "hello"],
        [PROTO, "kept"],
      ]),
    ),
  );
  service.place(BOUNDS);
  const state = await Effect.runPromise(service.open(path));
  check("open returns an app state", state.kind === "app" && state.name === "app", state);
  check(
    "the seed is visible before page scripts",
    await until(async () => (await ask("window.boot")) === "hello"),
    await ask("window.boot"),
  );
  check(
    "the page sees the __proto__ key",
    (await ask("window.bootKeys")) === `${PROTO},greeting`,
    await ask("window.bootKeys"),
  );
  check("the phase becomes live", await until(() => states.at(-1)?.phase === "live"), states.at(-1));

  await ask("localStorage.setItem('note','first');localStorage.other='second'");
  check(
    "setItem reaches main and is saved",
    await until(() => savedData(path).get("note") === "first" && savedData(path).get("other") === "second"),
    [...savedData(path)],
  );
  check("the __proto__ key survives a save", savedData(path).get(PROTO) === "kept", [...savedData(path)]);
  await ask(`localStorage.setItem('${PROTO}','changed')`);
  check("a page can change the __proto__ key", await until(() => savedData(path).get(PROTO) === "changed"));

  const loadId = await ask("window.loadId");
  changeRemotely(path, "greeting", "bonjour");
  check(
    "a remote change arrives as a storage event without a reload",
    (await until(async () => (await ask("events.join()")) === "greeting=bonjour")) &&
      (await ask("localStorage.getItem('greeting')")) === "bonjour" &&
      (await ask("window.loadId")) === loadId,
    await ask("events.join()"),
  );

  await ask("localStorage.setItem('activeTab','two');localStorage.setItem('mine','x')");
  await settle(1_200);
  check("local keys are not saved to the server", !savedData(path).has("activeTab") && !savedData(path).has("mine"));
  check(
    "local keys are saved on this computer",
    (await readFile(localFile, "utf8").catch(() => "")).includes("activeTab"),
  );

  check(
    "the page has no Node or Electron access",
    (await ask(
      "[typeof require, typeof process, typeof ipcRenderer, typeof window.codebot, typeof window.electron].join()",
    )) === "undefined,undefined,undefined,undefined,undefined",
  );

  const requests: string[] = [];
  const server = createServer((request, response) => {
    requests.push(request.url ?? "");
    response.setHeader("Access-Control-Allow-Origin", "*");
    response.end("private");
  });
  server.on("upgrade", (request, socket) => {
    requests.push(`upgrade ${request.url}`);
    socket.destroy();
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  const port = typeof address === "object" && address ? address.port : 0;
  await ask(`Promise.allSettled([
    fetch('http://127.0.0.1:${port}/fetch',{mode:'no-cors'}), fetch('http://localhost:${port}/fetch-name',{mode:'no-cors'}),
    new Promise(r=>{const i=new Image();i.onload=i.onerror=r;i.src='http://127.0.0.1:${port}/image'}),
    new Promise(r=>{const s=document.createElement('script');s.onload=s.onerror=r;s.src='http://127.0.0.1:${port}/script';document.head.append(s)}),
    new Promise(r=>{const w=new WebSocket('ws://127.0.0.1:${port}/socket');w.onopen=w.onerror=w.onclose=r}),
    new Promise(r=>{const f=document.createElement('iframe');f.id='privateFrame';f.src='http://127.0.0.1:${port}/frame';f.onload=f.onerror=r;document.body.append(f);setTimeout(r,1500)}),
  ]).then(()=>'done')`);
  check("no private-network request arrives", requests.length === 0, requests);
  await ask("document.getElementById('privateFrame')?.remove()");
  server.close();

  let appHits = 0;
  for (const scheme of ["codebot-app", "codebot-attachment"])
    session.defaultSession.protocol.handle(scheme, () => {
      appHits += 1;
      return new Response("secret", { headers: { "Access-Control-Allow-Origin": "*" } });
    });
  const reach =
    await ask(`Promise.all(['codebot-app://app/index.html','codebot-attachment://a/b','file:///etc/hosts'].map(u=>Promise.all([
    fetch(u).then(()=>'reached',()=>'blocked'),
    new Promise(r=>{const i=new Image();i.onload=()=>r('reached');i.onerror=()=>r('blocked');i.src=u})]))).then(r=>r.flat().join())`);
  check("codebot-* and file: are blocked", appHits === 0 && !reach.includes("reached"), { reach, appHits });

  const permissions = await ask(`Promise.all([
    Notification.requestPermission(), navigator.mediaDevices.getUserMedia({audio:true}).then(()=>'granted',()=>'denied'),
    new Promise(r=>navigator.geolocation.getCurrentPosition(()=>r('granted'),()=>r('denied'))),
    navigator.clipboard.readText().then(()=>'granted',()=>'denied')]).then(r=>r.join())`);
  check("all permissions are denied", permissions === "denied,denied,denied,denied", permissions);
  notes.webrtc = await ask(
    "new Promise(r=>{try{const p=new RTCPeerConnection();p.createDataChannel('x');p.onicecandidate=e=>{if(e.candidate)r('candidate '+e.candidate.type)};p.createOffer().then(o=>p.setLocalDescription(o)).catch(e=>r('refused '+e.name));setTimeout(()=>r('no candidate'),1500)}catch(e){r('refused '+e.name)}})",
  );
  check("WebRTC finds no network candidate", !notes.webrtc.startsWith("candidate"), notes.webrtc);

  const url = pageContents()?.getURL();
  await ask("location.href='https://example.com/auto'");
  await ask("document.getElementById('out').click()");
  await ask("window.open('https://example.com/auto-popup')");
  await ask("location.href='codebot-app://app/index.html'");
  await settle(500);
  check("script navigation and popups are dropped", opened.length === 0 && pageContents()?.getURL() === url, opened);
  await click(250, 20);
  check("a script redirect after a click is dropped", !opened.includes("https://example.com/script"), opened);
  await settle(1_100);
  await click(20, 20);
  check("a clicked link opens outside", opened.join() === "https://example.com/clicked", opened);
  await click(130, 20);
  check(
    "a clicked popup opens outside only",
    opened.at(-1) === "https://example.com/popup" && (await ask("window.popResult")) === "null",
    opened,
  );
  check("the page stays in place", pageContents()?.getURL() === url && (await ask("window.loadId")) === loadId);
  check(
    "a blocked permission does not open a window",
    BrowserWindow.getAllWindows().length === 1,
    BrowserWindow.getAllWindows().length,
  );

  const frame =
    await ask(`new Promise(r=>{addEventListener('message',e=>r(String(e.data)),{once:true});const f=document.createElement('iframe');
    f.src='data:text/html,'+encodeURIComponent("<script>let p='readable';try{parent.localStorage.length}catch(e){p='blocked'}let s='own';try{s=String(localStorage.getItem('greeting'))}catch(e){s='blocked'}parent.postMessage([typeof __cloudsyncDump,typeof webkit,typeof require,p,s].join(),'*')<\\/script>");document.body.append(f);setTimeout(()=>r('silent'),3000)})`);
  check(
    "a subframe has no shim, no bridge and no seed",
    frame === "undefined,undefined,undefined,blocked,blocked",
    frame,
  );
  const inner = await ask(
    `new Promise(r=>{const f=document.createElement('iframe');f.srcdoc='<p>x</p>';f.onload=()=>r([typeof f.contentWindow.__cloudsyncDump,f.contentWindow.Object.keys(f.contentWindow.localStorage).length].join());document.body.append(f)})`,
  );
  check("a same-origin subframe gets no shim", inner === "undefined,0", inner);
  const selfFrame = await ask(
    `new Promise(r=>{const f=document.createElement('iframe');f.src=location.href;f.onload=()=>{try{r(String(f.contentDocument&&f.contentDocument.body.textContent.includes('out')))}catch(e){r('blocked')}};document.body.append(f);setTimeout(()=>r('silent'),1500)})`,
  );
  check("the page cannot load itself in a subframe", selfFrame !== "true", selfFrame);
  await ask("document.querySelectorAll('iframe').forEach(f=>f.remove())");

  const messageBox = dialog.showMessageBox;
  const shown: string[] = [];
  let responsive = false;
  Object.assign(dialog, {
    showMessageBox: async (...parameters: { message?: string }[]) => {
      shown.push(parameters.at(-1)?.message ?? "");
      await settle(300);
      return { response: 0, checkboxChecked: false };
    },
  });
  setTimeout(() => {
    responsive = true;
  }, 50);
  const confirmed = await ask("alert('a'.repeat(100000)), String(confirm('sure?'))");
  Object.assign(dialog, { showMessageBox: messageBox });
  check(
    "alert and confirm work and do not block main",
    confirmed === "true" && responsive && shown.length === 2 && (shown[0]?.length ?? 0) <= 4000,
    { confirmed, shown: shown.map((text) => text.length) },
  );

  const downloads: string[] = [];
  pageContents()?.session.on("will-download", (_event, item) => {
    downloads.push(`${item.getState()} ${item.getSavePath()}`);
    item.once("done", (_done, state) => downloads.push(state));
  });
  await settle(5_100);
  let prevented = false;
  pageContents()?.session.once("will-download", (event) => {
    prevented = event.defaultPrevented;
  });
  await ask("(()=>{const a=document.createElement('a');a.href='data:text/plain,x';a.download='x.txt';a.click()})()");
  await settle(1_000);
  check(
    "a download with no click is refused",
    !downloads.includes("completed") && (prevented || downloads.length === 0),
    { prevented, downloads },
  );

  await ask("localStorage.setItem('late','before reload');location.reload()");
  check(
    "a page reload keeps the current data",
    (await until(async () => {
      const id = await ask("window.loadId");
      return id !== loadId && id !== "undefined" && !id.startsWith("error");
    })) && (await until(async () => (await ask("localStorage.getItem('late')")) === "before reload")),
  );
  check("the reloaded edit is saved", await until(() => savedData(path).get("late") === "before reload"));
  check("local keys return after a reload", (await ask("localStorage.getItem('activeTab')")) === "two");

  const crashId = await ask("window.loadId");
  pageContents()?.forcefullyCrashRenderer();
  check(
    "a crashed page starts again with its data",
    await until(async () => {
      const id = await ask("window.loadId");
      return id !== crashId && /^0\./.test(id) && (await ask("localStorage.getItem('late')")) === "before reload";
    }),
  );

  await ask("localStorage.setItem('big','x'.repeat(8000001))");
  check("oversized data is refused", await until(() => states.at(-1)?.phase === "too-large"), states.at(-1));
  check("oversized data is not saved", !savedData(path).has("big"));
  await ask("localStorage.removeItem('big')");
  await ask("localStorage.setItem('quick','at close')");
  await Effect.runPromise(service.close());
  check("close saves an edit inside the debounce", savedData(path).get("quick") === "at close", [...savedData(path)]);
  check("close destroys the page", await until(() => pageContents() === null));
  check("the local keys file has no page path", !(await readFile(localFile, "utf8")).includes(path));
}

async function reloadChecks(service: LivePagesService): Promise<void> {
  const path = "/reload.live";
  store(path, encodeLiveApp(RELOAD_HTML, new Map([["score", "1"]])));
  await Effect.runPromise(service.open(path));
  await until(async () => (await ask("window.score")) === "1");
  await until(async () => (await ask("document.readyState")) === "complete");
  await settle(200);
  const before = await ask("window.loadId");
  await click(20, 15);
  await pageContents()?.insertText("find me");
  await until(async () => (await ask("document.getElementById('filter').value")) === "find me");
  changeRemotely(path, "score", "2");
  check(
    "an update waits while a field has focus",
    await until(() => states.at(-1)?.phase === "update-waiting"),
    states.at(-1),
  );
  check("the page did not reload while editing", (await ask("window.loadId")) === before);
  await ask("window.scrollTo(0,900);document.activeElement.blur()");
  check(
    "the remote change arrives through a reload",
    await until(async () => (await ask("window.score")) === "2"),
    states.at(-1),
  );
  check(
    "the reload restores the field",
    await until(async () => (await ask("document.getElementById('filter').value")) === "find me"),
    await ask("document.getElementById('filter').value"),
  );
  check(
    "the reload restores the scroll position",
    await until(async () => (await ask("scrollY")) === "900"),
    await ask("scrollY"),
  );
  await ask("localStorage.setItem('pending','first page')");
  store("/second.live", encodeLiveApp(APP_HTML, new Map()));
  await Effect.runPromise(service.open("/second.live"));
  check("opening another page saves the first", savedData(path).get("pending") === "first page");
  check(
    "a person has one open page",
    webContents.getAllWebContents().filter((item) => item.getURL().startsWith(`${LIVE_PAGE_SCHEME}:`)).length <= 1,
  );

  store("/view.live", encodeLiveApp(APP_HTML, new Map([["greeting", "look"]])), false);
  await Effect.runPromise(service.open("/view.live"));
  await until(() => states.at(-1)?.phase === "read-only");
  await ask("localStorage.setItem('note','no')");
  await settle(1_500);
  check(
    "a read-only page is never saved",
    files.get("/view.live")?.puts === 0 && states.at(-1)?.canEdit === false,
    states.at(-1),
  );

  const missing = await Effect.runPromise(service.open("/gone.live"));
  check(
    "a missing page reports its phase",
    missing.phase === "missing" && (await until(() => pageContents() === null)),
    missing,
  );
}

async function windowChecks(service: LivePagesService, window: BrowserWindow): Promise<void> {
  store("/window.live", encodeLiveApp(APP_HTML, new Map([["greeting", "w"]])));
  await Effect.runPromise(service.open("/window.live"));
  await until(async () => (await ask("window.boot")) === "w");
  const visible = () =>
    window.contentView.children.some((child) => child.getVisible() && child.getBounds().width === 600);
  check("a placed page is visible", visible());
  service.place({ x: -50, y: -50, width: 5_000, height: 5_000 });
  const content = window.getContentBounds();
  check(
    "bounds stay inside the window",
    window.contentView.children.every((child) => {
      const bounds = child.getBounds();
      return bounds.x >= 0 && bounds.y >= 0 && bounds.width <= content.width && bounds.height <= content.height;
    }),
  );
  service.place(null);
  const hidden = () =>
    window.contentView.children.every((child) => !child.getVisible() || child.getBounds().width === 0);
  check(
    "a page with no place is hidden",
    hidden(),
    window.contentView.children.map((child) => child.getBounds()),
  );
  service.place(BOUNDS);
  check("a page shows again at its place", visible());
  await ask("localStorage.setItem('hide','saved on hide')");
  let announced = false;
  window.once("hide", () => {
    announced = true;
  });
  window.hide();
  const hides = await until(hidden);
  if (announced) check("a hidden window hides the page", hides);
  else process.stdout.write("skip a hidden window hides the page: the system announced no hide\n");
  check("a hidden window saves the page", await until(() => savedData("/window.live").get("hide") === "saved on hide"));
  window.showInactive();
  check("a shown window shows the page again", await until(visible));
  await ask("localStorage.setItem('gone','saved on reload')");
  window.webContents.reload();
  check("a renderer reload closes the page", await until(() => pageContents() === null));
  check("a renderer reload saves the page", savedData("/window.live").get("gone") === "saved on reload");

  service.place(BOUNDS);
  await Effect.runPromise(service.open("/window.live"));
  await until(async () => (await ask("window.boot")) === "w");
  await ask("localStorage.setItem('out','saved on sign-out')");
  if (beforeSignOut) await Effect.runPromise(beforeSignOut());
  check(
    "sign-out saves and closes the page",
    savedData("/window.live").get("out") === "saved on sign-out" && (await until(() => pageContents() === null)),
  );
  check("sign-out reports its phase", states.at(-1)?.phase === "signed-out", states.at(-1));
  record = null;
  const refused = await Effect.runPromise(service.open("/window.live"));
  check(
    "a signed-out account opens no page",
    refused.phase === "signed-out" && (await until(() => pageContents() === null)),
  );
  record = RECORD;
}

async function docChecks(service: LivePagesService): Promise<void> {
  const path = "/notes.live";
  store(path, "");
  const state = await Effect.runPromise(service.open(path));
  check("open returns a document state", state.kind === "doc", state);
  check("the document editor loads", await until(() => states.at(-1)?.phase === "live", 15_000), states.at(-1));
  check(
    "the document page blocks eval and network",
    (await ask("(()=>{try{return String(Function('return 1')())}catch{return 'blocked'}})()")) === "blocked" &&
      (await ask("fetch('https://example.com').then(()=>'reached',()=>'blocked')")) === "blocked",
  );
  const type = async (text: string) => {
    await ask("document.querySelector('.ProseMirror').focus()");
    pageContents()?.focus();
    await pageContents()?.insertText(text);
  };
  await type("Hello from A. ");
  check(
    "a document edit is saved",
    await until(() => isLiveDoc(files.get(path)?.text ?? "") && (files.get(path)?.text ?? "").includes("Hello from A")),
    { page: await ask("document.querySelector('.ProseMirror').textContent"), phase: states.at(-1) },
  );
  const first = files.get(path)?.text ?? "";

  await Effect.runPromise(service.close());
  store("/copy.live", first);
  await Effect.runPromise(service.open("/copy.live"));
  await until(() => states.at(-1)?.phase === "live", 15_000);
  await type("Added by B. ");
  await until(() => (files.get("/copy.live")?.text ?? "").includes("Added by B"));
  const second = files.get("/copy.live")?.text ?? "";
  check("a saved document opens again", second.includes("Hello from A") && second.includes("Added by B"));

  await Effect.runPromise(service.open(path));
  await until(() => states.at(-1)?.phase === "live", 15_000);
  await type("Local line. ");
  await until(() => (files.get(path)?.text ?? "").includes("Local line"));
  store(path, second);
  check(
    "a remote document merge shows and keeps local text",
    await until(async () => {
      const text = await ask("document.querySelector('.ProseMirror').textContent");
      return text.includes("Added by B") && text.includes("Hello from A") && text.includes("Local line");
    }, 12_000),
    await ask("document.querySelector('.ProseMirror').textContent"),
  );
  await ask("document.querySelector('.ProseMirror').focus()");
  await pageContents()?.insertText("Last. ");
  await Effect.runPromise(service.close());
  check("close saves a document edit", (files.get(path)?.text ?? "").includes("Last."));

  await Effect.runPromise(service.open("/copy.live"));
  await until(() => states.at(-1)?.phase === "live", 15_000);
  const damaged = second.replace(/(id="cloudsync-live-state">)[^<]*/u, "$1%%damaged%%");
  store("/copy.live", damaged);
  check(
    "a damaged document is reported",
    damaged !== second && (await until(() => states.at(-1)?.phase === "unreadable", 12_000)),
    states.at(-1),
  );
  await type("After the damage. ");
  await Effect.runPromise(service.close());
  check("a damaged document is not overwritten", files.get("/copy.live")?.text === damaged);

  store("/future.live", "<p>not a live doc</p>");
  await Effect.runPromise(service.open("/future.live"));
  check(
    "an unknown document is read only",
    await until(() => states.at(-1)?.phase === "unknown-format", 15_000),
    states.at(-1),
  );
  await Effect.runPromise(service.close());
  check("an unknown document is never saved", files.get("/future.live")?.puts === 0);
}

async function fetchChecks(): Promise<void> {
  const seen: { method: string; url: string; body: string; headers: IncomingMessage["headers"] }[] = [];
  const server = createServer((request, response) => {
    let body = "";
    request.on("data", (chunk: Buffer) => {
      body += chunk.toString("utf8");
    });
    request.on("end", () => {
      seen.push({ method: request.method ?? "", url: request.url ?? "", body, headers: request.headers });
      if (request.url === "/redirect") response.writeHead(302, { Location: "/target" });
      else if (request.url === "/refused") response.writeHead(401, { "WWW-Authenticate": 'Basic realm="x"' });
      else if (request.method === "PROPFIND" || request.method === "SEARCH") response.writeHead(207, { ETag: '"one"' });
      else response.writeHead(200, { "OC-ETag": '"two"' });
      response.end("body");
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  const origin = `http://127.0.0.1:${typeof address === "object" && address ? address.port : 0}`;
  const send = (url: string, init: RequestInit) =>
    net.fetch(origin + url, { ...init, credentials: "omit", cache: "no-store", redirect: "error" });
  for (const method of ["PROPFIND", "SEARCH", "PUT"]) {
    const response = await send(`/${method}`, {
      method,
      body: Buffer.from("<x/>"),
      headers: { Authorization: "Basic eDp5", "If-Match": '"e"', Depth: "0", "User-Agent": "Smoke" },
    });
    const request = seen.at(-1);
    check(
      `net.fetch sends ${method} with its body and headers`,
      response.status === (method === "PUT" ? 200 : 207) &&
        request?.method === method &&
        request.body === "<x/>" &&
        request.headers.authorization === "Basic eDp5" &&
        request.headers["if-match"] === '"e"' &&
        request.headers.depth === "0" &&
        request.headers["user-agent"] === "Smoke",
      request,
    );
  }
  const redirected = await send("/redirect", {}).then(
    () => "followed",
    () => "rejected",
  );
  check(
    "net.fetch refuses a redirect",
    redirected === "rejected" && !seen.some(({ url }) => url === "/target"),
    redirected,
  );
  const refused = await send("/refused", { headers: { Authorization: "Basic eDp5" } }).then(
    (response) => response.status,
    (error: unknown) => String(error),
  );
  check("net.fetch returns a 401", refused === 401, refused);
  const aborted = await send("/slow", { signal: AbortSignal.abort() }).then(
    () => "sent",
    () => "aborted",
  );
  check("net.fetch follows an abort signal", aborted === "aborted");
  server.close();
}

async function main(): Promise<void> {
  await app.whenReady();
  const window = new BrowserWindow({ width: 640, height: 480, show: false, webPreferences: { sandbox: true } });
  await window.loadURL("data:text/html,<title>harness</title>");
  window.showInactive();
  const localFile = join(fixtureRoot, "profile", "live-keys.json");
  const localKeys = new LivePageLocalKeysFile(localFile);
  await Effect.runPromise(localKeys.load());
  const host = new LivePageHost({
    getWindow: () => window,
    preloadPath: argument("preload"),
    editorPath: argument("editor"),
    localKeys,
    openExternal: async (url) => {
      opened.push(url);
    },
    forwardShortcut: () => false,
  });
  const service = new LivePagesService({
    dav,
    host,
    localKeys,
    cloudSync: {
      record: () => record,
      onBeforeSignOut: (listener) => {
        beforeSignOut = listener;
        return () => {
          beforeSignOut = null;
        };
      },
    },
  });
  service.onChanged((state) => states.push(state));
  const groups: [string, () => Promise<void>][] = [
    ["app page", () => appChecks(service, localFile)],
    ["reload", () => reloadChecks(service)],
    ["window", () => windowChecks(service, window)],
    ["document", () => docChecks(service)],
    ["net.fetch", () => fetchChecks()],
  ];
  for (const [name, group] of groups) {
    try {
      await group();
    } catch (error) {
      check(`${name} group finished`, false, String(error instanceof Error ? error.stack : error));
    }
  }
  await Effect.runPromise(service.dispose());
  check("dispose leaves no page", await until(() => pageContents() === null));
}

function finish(failure?: unknown): Promise<void> {
  if (failure !== undefined) check("the harness finished", false, String(failure));
  const status = checks.every(({ ok }) => ok) ? "passed" : "failed";
  return writeFile(
    argument("report"),
    `${JSON.stringify({ status, electron: process.versions.electron, platform: process.platform, notes, checks }, null, 2)}\n`,
  );
}

main()
  .then(() => finish(), finish)
  .finally(() => app.exit(0));
