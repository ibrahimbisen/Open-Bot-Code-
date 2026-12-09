// Records what real Electron `safeStorage` (sync API, the one secret-storage-cipher.ts uses) does on macOS, for
// `crates/os/src/safe_storage` tests. It never touches the real Keychain: `--use-mock-keychain` makes Electron's
// OSCrypt use Chromium's FakeKeychainV2, whose password is always "mock_password". The app name is a throwaway one
// and the user data folder is a temporary folder.
//
// Run (from the repository root, macOS):
//   node_modules/electron/dist/Electron.app/Contents/MacOS/Electron --use-mock-keychain \
//     crates/os/tests/fixtures/safe_storage/record-electron-macos.mjs
// It writes `electron-macos.json` next to this file. Afterwards check that no Keychain item was made:
//   security find-generic-password -s "CodeBot SafeStorage Fixture Safe Storage"   (must say "could not be found")
import { createCipheriv, pbkdf2Sync } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { app, safeStorage } from "electron";

const APP_NAME = "CodeBot SafeStorage Fixture";
const OUTPUT = join(dirname(fileURLToPath(import.meta.url)), "electron-macos.json");

app.commandLine.appendSwitch("use-mock-keychain");
app.setName(APP_NAME);
const userData = mkdtempSync(join(tmpdir(), "codebot-safe-storage-fixture-"));
app.setPath("userData", userData);

function attempt(run) {
  try {
    return { value: run() };
  } catch (error) {
    return { error: error instanceof Error ? error.message : String(error) };
  }
}

const beforeReady = {
  available: safeStorage.isEncryptionAvailable(),
  encrypt: attempt(() => safeStorage.encryptString("x").toString("base64")),
  decrypt: attempt(() => safeStorage.decryptString(Buffer.from("v10abc"))),
};

// The key FakeKeychainV2 gives OSCrypt: PBKDF2-HMAC-SHA1("mock_password", "saltysalt", 1003, 16).
const mockKey = pbkdf2Sync("mock_password", "saltysalt", 1003, 16, "sha1");
const otherKey = pbkdf2Sync("another_password", "saltysalt", 1003, 16, "sha1");
const spaces = Buffer.alloc(16, 0x20);

function cbc(key, plain) {
  const cipher = createCipheriv("aes-128-cbc", key, spaces);
  return Buffer.concat([cipher.update(plain), cipher.final()]);
}

function cbcNoPadding(key, plain) {
  const cipher = createCipheriv("aes-128-cbc", key, spaces);
  cipher.setAutoPadding(false);
  return Buffer.concat([cipher.update(plain), cipher.final()]);
}

const prefixed = (prefix, body) => Buffer.concat([Buffer.from(prefix, "latin1"), body]);

const plaintexts = [
  "",
  "a",
  "hello secret",
  "0123456789abcdef",
  "x".repeat(100),
  "ünïcødé ✓ 😀",
  "line1\nline2\u0000end",
  '{"values":{"API_KEY":"sk-test-not-real"}}',
];

const crafted = {
  empty: Buffer.alloc(0),
  plainNoPrefix: Buffer.from("plain text"),
  obk1Blob: Buffer.concat([Buffer.from("obk1"), Buffer.alloc(40, 1)]),
  v10Only: Buffer.from("v10"),
  v10NotBlockMultiple: prefixed("v10", Buffer.alloc(5, 7)),
  v10BadPadding: prefixed("v10", cbcNoPadding(mockKey, Buffer.alloc(16, 0x41))),
  v10WrongKey: prefixed("v10", cbcNoPadding(otherKey, Buffer.alloc(16, 0x00))),
  v10EmptyPlain: prefixed("v10", cbc(mockKey, Buffer.alloc(0))),
  v10Utf8: prefixed("v10", cbc(mockKey, Buffer.from("ünïcødé ✓ 😀"))),
  v10InvalidUtf8: prefixed("v10", cbc(mockKey, Buffer.from([0x61, 0xff, 0xfe, 0x41, 0xc3]))),
  v10LoneSurrogateBytes: prefixed("v10", cbc(mockKey, Buffer.from([0xed, 0xa0, 0x80, 0x62]))),
  v11WithMockKey: prefixed("v11", cbc(mockKey, Buffer.from("secret"))),
  v20: prefixed("v20", cbc(mockKey, Buffer.from("secret"))),
};

app.whenReady().then(() => {
  app.dock?.hide();
  const result = {
    electron: process.versions.electron,
    chrome: process.versions.chrome,
    platform: process.platform,
    appName: app.getName(),
    password: "mock_password",
    beforeReady,
    available: safeStorage.isEncryptionAvailable(),
    encrypt: plaintexts.map((plain) => ({
      plain,
      ...attempt(() => safeStorage.encryptString(plain).toString("base64")),
    })),
    decrypt: Object.fromEntries(
      Object.entries(crafted).map(([label, blob]) => [
        label,
        { blob: blob.toString("base64"), ...attempt(() => safeStorage.decryptString(blob)) },
      ]),
    ),
    loneSurrogate: attempt(() => safeStorage.encryptString("a\ud800b").toString("base64")),
  };
  writeFileSync(OUTPUT, `${JSON.stringify(result, null, 2)}\n`);
  rmSync(userData, { recursive: true, force: true });
  app.quit();
});
