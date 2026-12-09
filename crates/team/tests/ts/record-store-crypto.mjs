// Records the crypto of src/main/team-store.ts with node:crypto: ed25519 PEM keys, signatures, scrypt password hashes,
// token hashes and the fingerprint. Run with node >= 20: node crates/team/tests/ts/record-store-crypto.mjs
import { createHash, generateKeyPairSync, randomBytes, scryptSync, sign } from "node:crypto";
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const cases = [];
for (let index = 0; index < 4; index += 1) {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519", {
    publicKeyEncoding: { type: "spki", format: "pem" },
    privateKeyEncoding: { type: "pkcs8", format: "pem" },
  });
  const message = `transcript ${index} ${randomBytes(8).toString("base64url")}`;
  cases.push({
    publicKey,
    privateKey,
    fingerprint: createHash("sha256").update(publicKey).digest("base64url"),
    message,
    signature: sign(null, Buffer.from(message), privateKey).toString("base64url"),
  });
}
const passwords = [];
for (const password of ["correct horse battery", "pässwörd-with-ünicode-123", "x".repeat(256)]) {
  const salt = randomBytes(16).toString("base64url");
  passwords.push({ password, salt, hash: Buffer.from(scryptSync(password, salt, 64)).toString("base64url") });
}
const tokens = ["a".repeat(43), "Zm9v-_Bar0123456789"].map((token) => ({
  token,
  hash: createHash("sha256").update(token).digest("base64url"),
}));
writeFileSync(join(here, "..", "fixtures", "team-store-crypto.json"), `${JSON.stringify({ keys: cases, passwords, tokens }, null, 2)}\n`);
