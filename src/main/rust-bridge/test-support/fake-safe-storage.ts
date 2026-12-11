// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: test doubles and parsed fixtures: the stubs hold only the members the test reads.
// A stand-in for Electron's `app` and `safeStorage` with the keys of `codebot_os::safe_storage::test_keys`, so that
// the TypeScript secret cipher and the Rust one (services-probe with CODEBOT_SAFE_STORAGE_TEST_PASSWORD) use the same
// keys. macOS is Electron's own algorithm (services-secrets.test.ts checks it against the bytes that real Electron
// 45 wrote, crates/os/tests/fixtures/safe_storage/electron-macos.json); Linux and Windows use the OSCrypt formats
// with a key made from the test password (the real keys come from the keyring and from DPAPI).
import { createCipheriv, createDecipheriv, pbkdf2Sync, randomBytes } from "node:crypto";
import type { SecretStorageElectron } from "../../secret-storage-cipher";

/** Electron's error texts (`crates/os/src/safe_storage.rs`, `texts`). */
const SAFE_STORAGE_TEXTS = {
  notReady: "safeStorage cannot be used before app is ready",
  encryptUnavailable:
    "Error while encrypting the text provided to safeStorage.encryptString. Encryption is not available.",
  decryptUnavailable:
    "Error while decrypting the ciphertext provided to safeStorage.decryptString. Decryption is not available.",
  notEncrypted:
    "Error while decrypting the ciphertext provided to safeStorage.decryptString. Ciphertext does not appear to be encrypted.",
  decryptFailed: "Error while decrypting the ciphertext provided to safeStorage.decryptString.",
} as const;

const V10 = Buffer.from("v10");
const V11 = Buffer.from("v11");
const CBC_IV = Buffer.alloc(16, " ");
const SALT = "saltysalt";

const derive = (password: string, iterations: number, length: number) =>
  pbkdf2Sync(Buffer.from(password, "utf8"), SALT, iterations, length, "sha1");

/** Electron hands a JS string to OSCrypt as WTF-8: a lone surrogate becomes three bytes (ED A0 80), not U+FFFD. */
export function wtf8(text: string): Buffer {
  const bytes: number[] = [];
  for (let index = 0; index < text.length; index++) {
    let code = text.charCodeAt(index);
    if (code >= 0xd800 && code <= 0xdbff && index + 1 < text.length) {
      const low = text.charCodeAt(index + 1);
      if (low >= 0xdc00 && low <= 0xdfff) {
        code = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
        index++;
      }
    }
    if (code < 0x80) bytes.push(code);
    else if (code < 0x800) bytes.push(0xc0 | (code >> 6), 0x80 | (code & 63));
    else if (code < 0x10000) bytes.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));
    else bytes.push(0xf0 | (code >> 18), 0x80 | ((code >> 12) & 63), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));
  }
  return Buffer.from(bytes);
}

function cbcSeal(key: Buffer, plain: Buffer): Buffer {
  const cipher = createCipheriv("aes-128-cbc", key, CBC_IV);
  return Buffer.concat([cipher.update(plain), cipher.final()]);
}

function cbcOpen(key: Buffer, body: Buffer): Buffer | null {
  if (body.length === 0 || body.length % 16 !== 0) return null;
  try {
    const decipher = createDecipheriv("aes-128-cbc", key, CBC_IV);
    return Buffer.concat([decipher.update(body), decipher.final()]);
  } catch {
    return null;
  }
}

function gcmSeal(key: Buffer, plain: Buffer): Buffer {
  const nonce = randomBytes(12);
  const cipher = createCipheriv("aes-256-gcm", key, nonce);
  const sealed = Buffer.concat([cipher.update(plain), cipher.final()]);
  return Buffer.concat([V10, nonce, sealed, cipher.getAuthTag()]);
}

function gcmOpen(key: Buffer, body: Buffer): Buffer | null {
  if (body.length < 12 + 16) return null;
  try {
    const decipher = createDecipheriv("aes-256-gcm", key, body.subarray(0, 12));
    decipher.setAuthTag(body.subarray(body.length - 16));
    return Buffer.concat([decipher.update(body.subarray(12, body.length - 16)), decipher.final()]);
  } catch {
    return null;
  }
}

export interface FakeElectronOptions {
  platform: "darwin" | "linux" | "win32";
  /** The test password. Linux: "" means no keyring key (v10 only, encryption not available). */
  password: string;
  userData: string;
  appName?: string;
  /** macOS and Windows: false when the key store gave no key (a denied Keychain prompt). */
  keyAvailable?: boolean;
  ready?: boolean;
  /** Linux: `getSelectedStorageBackend()`. */
  backend?: string;
}

export interface FakeElectron extends SecretStorageElectron {
  /** Change these between calls: `app.isReady()`, and whether the key store gives a key. */
  state: { ready: boolean; keyAvailable: boolean };
}

/** Electron's `app` and `safeStorage` with the test keys of `test_keys(platform, password)`. */
export function fakeElectron(options: FakeElectronOptions): FakeElectron {
  const { platform, password } = options;
  const state = {
    ready: options.ready ?? true,
    keyAvailable: options.keyAvailable ?? (platform !== "linux" || password !== ""),
  };
  const macKey = derive(password, 1003, 16);
  const linuxV10 = derive("peanuts", 1, 16);
  const linuxV11 = password === "" ? null : derive(password, 1, 16);
  const linuxEmpty = derive("", 1, 16);
  const windowsKey = derive(password, 1, 32);
  const available = () => state.ready && state.keyAvailable;

  const seal = (plain: Buffer): Buffer => {
    if (platform === "win32") return gcmSeal(windowsKey, plain);
    if (plain.length === 0) return Buffer.alloc(0);
    if (platform === "darwin") return Buffer.concat([V10, cbcSeal(macKey, plain)]);
    return linuxV11 ? Buffer.concat([V11, cbcSeal(linuxV11, plain)]) : Buffer.concat([V10, cbcSeal(linuxV10, plain)]);
  };
  const open = (blob: Buffer): Buffer | null => {
    const prefix = blob.subarray(0, 3);
    const body = blob.subarray(3);
    if (platform === "darwin") return prefix.equals(V10) ? cbcOpen(macKey, body) : null;
    if (platform === "win32") return prefix.equals(V10) ? gcmOpen(windowsKey, body) : null;
    const key = prefix.equals(V10) ? linuxV10 : prefix.equals(V11) ? linuxV11 : null;
    if (!key) return null;
    return cbcOpen(key, body) ?? cbcOpen(linuxEmpty, body);
  };

  return {
    state,
    app: {
      isReady: () => state.ready,
      getName: () => options.appName ?? "CodeBot Secret Stores Test",
      getPath: () => options.userData,
    },
    safeStorage: {
      isEncryptionAvailable: available,
      getSelectedStorageBackend: () =>
        (platform === "linux" ? (options.backend ?? "gnome_libsecret") : "unknown") as ReturnType<
          Electron.SafeStorage["getSelectedStorageBackend"]
        >,
      encryptString: (text: string) => {
        if (!state.ready) throw new Error(SAFE_STORAGE_TEXTS.notReady);
        if (!available()) throw new Error(SAFE_STORAGE_TEXTS.encryptUnavailable);
        return seal(wtf8(text));
      },
      decryptString: (blob: Buffer) => {
        if (!state.ready) throw new Error(SAFE_STORAGE_TEXTS.notReady);
        if (!available()) throw new Error(SAFE_STORAGE_TEXTS.decryptUnavailable);
        if (blob.length === 0) return "";
        const prefix = blob.subarray(0, 3);
        if (!prefix.equals(V10) && !prefix.equals(V11)) throw new Error(SAFE_STORAGE_TEXTS.notEncrypted);
        const plain = open(blob);
        if (!plain) throw new Error(SAFE_STORAGE_TEXTS.decryptFailed);
        return plain.toString("utf8");
      },
    },
  };
}
