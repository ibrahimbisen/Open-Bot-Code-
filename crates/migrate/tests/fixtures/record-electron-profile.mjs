// Records a Chromium profile with real Electron, for `crates/migrate` tests: the renderer's localStorage and IndexedDB
// on the app origin `codebot-app://app` (the scheme and privileges of src/main/index.ts), and a browser partition
// (`persist:codebot-browser-profile-fixture`) with cookies and a site's localStorage, as the Electron app leaves them.
// It never touches the real Keychain or the user's profile: `--use-mock-keychain` makes OSCrypt use the password
// "mock_password", the app name is a throwaway one, and the profile is the folder given on the command line.
//
// Run from the repository root (macOS), twice on the same new folder (the second run changes values, so the
// LevelDB folders hold more than one log and table):
//   E=node_modules/electron/dist/Electron.app/Contents/MacOS/Electron
//   $E --use-mock-keychain crates/migrate/tests/fixtures/record-electron-profile.mjs first <profile>
//   $E --use-mock-keychain crates/migrate/tests/fixtures/record-electron-profile.mjs second <profile>
// The second run writes `<profile>/expected.json`: what the profile must hold.
import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { BrowserWindow, app, protocol, session } from "electron";

const APP_NAME = "CodeBot Migration Fixture";
const PARTITION = "persist:codebot-browser-profile-fixture";
const [phase, profileArgument] = process.argv.slice(-2);
if (!["first", "second"].includes(phase) || !profileArgument) {
  console.error("usage: Electron --use-mock-keychain record-electron-profile.mjs first|second <profile folder>");
  process.exit(2);
}
const profile = resolve(profileArgument);

app.commandLine.appendSwitch("use-mock-keychain");
app.setName(APP_NAME);
app.setPath("userData", profile);
app.dock?.hide();
protocol.registerSchemesAsPrivileged([
  { scheme: "codebot-app", privileges: { standard: true, secure: true, supportFetchAPI: true } },
]);

const PAGE = "<!doctype html><meta charset=utf-8><title>fixture</title><p>fixture</p>";
const page = () => new Response(PAGE, { headers: { "content-type": "text/html; charset=utf-8" } });

const firstRendererScript = String.raw`(async () => {
  localStorage.clear();
  localStorage.setItem("codebot:composer-drafts", JSON.stringify({ "agent-1": { text: "Draft with ünïcødé ✓ and 😀", at: 1 } }));
  localStorage.setItem("codebot:left-panel-width", "312");
  localStorage.setItem("codebot:keyboard-shortcuts", "{\"send\":\"Mod+Enter\"}");
  localStorage.setItem("codebot.appearance", "dark");
  localStorage.setItem("codebot:latin1-only", "café ÿ");
  localStorage.setItem("codebot:to-delete", "gone after the second run");
  localStorage.setItem("codebot:to-change", "first value");
  localStorage.setItem("codebot:lone-surrogate", "a\ud800b");
  localStorage.setItem("codebot:empty", "");
  localStorage.setItem("ключ-🔑", "значение");
  for (let i = 0; i < 400; i += 1) localStorage.setItem("codebot:bulk:" + String(i).padStart(4, "0"), "v" + i + ":" + "x".repeat(i % 97));
  localStorage.setItem("codebot:big", "B".repeat(600000));
  const db = await new Promise((done, fail) => {
    const open = indexedDB.open("codebot-backdrops", 1);
    open.onupgradeneeded = () => open.result.createObjectStore("backdrops", { keyPath: "id" });
    open.onsuccess = () => done(open.result);
    open.onerror = () => fail(open.error);
  });
  const bytes = (seed, size) => { const out = new Uint8Array(size); let x = seed; for (let i = 0; i < size; i += 1) { x = (x * 1103515245 + 12345) >>> 0; out[i] = x >>> 24; } return out; };
  const records = [
    { id: "backdrop-small", name: "Small PNG", kind: "image", mimeType: "image/png", blob: new Blob([bytes(1, 3000)], { type: "image/png" }), createdAt: 1700000000001 },
    { id: "backdrop-big", name: "Big video ünï", kind: "video", mimeType: "video/mp4", blob: new Blob([bytes(2, 300000)], { type: "video/mp4" }), createdAt: 1700000000002 },
    { id: "backdrop-removed", name: "Removed later", kind: "page", mimeType: "text/html", blob: new Blob([bytes(3, 100)], { type: "text/html" }), createdAt: 1700000000003 },
  ];
  await new Promise((done, fail) => {
    const tx = db.transaction("backdrops", "readwrite");
    for (const record of records) tx.objectStore("backdrops").put(record);
    tx.oncomplete = done;
    tx.onerror = () => fail(tx.error);
  });
  db.close();
  return "ok";
})()`;

const secondRendererScript = String.raw`(async () => {
  localStorage.removeItem("codebot:to-delete");
  localStorage.setItem("codebot:to-change", "second value");
  localStorage.setItem("codebot:added-later", "added in the second run");
  for (let i = 0; i < 50; i += 1) localStorage.removeItem("codebot:bulk:" + String(i).padStart(4, "0"));
  const db = await new Promise((done, fail) => {
    const open = indexedDB.open("codebot-backdrops", 1);
    open.onsuccess = () => done(open.result);
    open.onerror = () => fail(open.error);
  });
  await new Promise((done, fail) => {
    const tx = db.transaction("backdrops", "readwrite");
    tx.objectStore("backdrops").delete("backdrop-removed");
    tx.oncomplete = done;
    tx.onerror = () => fail(tx.error);
  });
  const all = await new Promise((done, fail) => {
    const request = db.transaction("backdrops").objectStore("backdrops").getAll();
    request.onsuccess = () => done(request.result);
    request.onerror = () => fail(request.error);
  });
  const backdrops = [];
  for (const record of all) {
    const data = new Uint8Array(await record.blob.arrayBuffer());
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", data));
    backdrops.push({ id: record.id, name: record.name, kind: record.kind, mimeType: record.mimeType, createdAt: record.createdAt, blobType: record.blob.type, size: data.length, sha256: Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("") });
  }
  db.close();
  const local = {};
  for (let i = 0; i < localStorage.length; i += 1) {
    const key = localStorage.key(i);
    local[key] = localStorage.getItem(key);
  }
  const units = (text) => Array.from({ length: text.length }, (_, i) => text.charCodeAt(i));
  const localUnits = Object.entries(local).map(([key, value]) => ({ key: units(key), value: value.length > 2000 ? { length: value.length, sha256: null } : units(value) }));
  return JSON.stringify({ localKeys: Object.keys(local).length, localUnits, backdrops });
})()`;

const siteScript = String.raw`(() => {
  localStorage.setItem("token", "site-token-123");
  localStorage.setItem("ünï", "✓");
  return "ok";
})()`;

const COOKIES = [
  { url: "https://example.test/", name: "sid", value: "session-abc", httpOnly: true, secure: true, sameSite: "lax", expirationDate: 4102444800 },
  { url: "https://example.test/app", name: "pref", value: "dark%20mode", path: "/app", sameSite: "strict", expirationDate: 4102444800 },
  { url: "https://sub.example.test/", name: "wide", value: "v", domain: ".example.test", sameSite: "no_restriction", secure: true, expirationDate: 4102444800 },
  { url: "http://plain.test/", name: "plain", value: "1", expirationDate: 4102444800 },
];

async function run() {
  await app.whenReady();
  session.defaultSession.protocol.handle("codebot-app", page);
  const partition = session.fromPartition(PARTITION);
  partition.protocol.handle("https", page);
  const window = new BrowserWindow({ show: false, webPreferences: { sandbox: true, contextIsolation: true } });
  await window.loadURL("codebot-app://app/index.html");
  const site = new BrowserWindow({ show: false, webPreferences: { partition: PARTITION, sandbox: true, contextIsolation: true } });
  await site.loadURL("https://example.test/");
  if (phase === "first") {
    await window.webContents.executeJavaScript(firstRendererScript);
    await site.webContents.executeJavaScript(siteScript);
    for (const cookie of COOKIES) await partition.cookies.set(cookie);
    await partition.cookies.set({ url: "https://example.test/", name: "session-only", value: "temporary" });
  } else {
    const state = JSON.parse(await window.webContents.executeJavaScript(secondRendererScript));
    await partition.cookies.remove("http://plain.test/", "plain");
    await partition.cookies.set({ url: "https://example.test/", name: "sid", value: "session-changed", httpOnly: true, secure: true, sameSite: "lax", expirationDate: 4102444800 });
    const cookies = (await partition.cookies.get({})).filter((c) => !c.session).map((c) => ({ name: c.name, value: c.value, domain: c.domain, path: c.path, secure: c.secure, httpOnly: c.httpOnly, sameSite: c.sameSite, expirationDate: c.expirationDate }));
    const big = "B".repeat(600000);
    writeFileSync(
      join(profile, "expected.json"),
      `${JSON.stringify({ electron: process.versions.electron, chrome: process.versions.chrome, appName: APP_NAME, origin: "codebot-app://app", partition: PARTITION, bigSha256: createHash("sha256").update(Buffer.from(big, "utf16le")).digest("hex"), ...state, cookies }, null, 2)}\n`,
    );
  }
  await session.defaultSession.flushStorageData();
  partition.flushStorageData();
  await partition.cookies.flushStore();
  window.destroy();
  site.destroy();
  setTimeout(() => app.quit(), 500);
}

run().catch((error) => {
  console.error(error);
  app.exit(1);
});
