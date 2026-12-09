// Sanity check of the parsed RFC values with Node's OpenSSL (catches a parse slip, not a spec error).
import { readFileSync } from "node:fs";
import { createPublicKey, createPrivateKey, diffieHellman, verify, createHmac, hkdfSync } from "node:crypto";
const d = JSON.parse(readFileSync(process.argv[2], "utf8"));
const h = (s) => Buffer.from(s, "hex");
const b64u = (b) => Buffer.from(b).toString("base64url");
let ok = true;
const check = (name, good) => { ok &&= good; console.log(name, good ? "ok" : "MISMATCH"); };
for (const v of d.hkdf) check(v.name, Buffer.from(hkdfSync("sha256", h(v.ikm), h(v.salt), h(v.info), v.length)).toString("hex") === v.okm);
for (const v of d.hmac) {
  check(v.name + " sha256", createHmac("sha256", h(v.key)).update(h(v.data)).digest("hex") === v.sha256);
  check(v.name + " sha512", createHmac("sha512", h(v.key)).update(h(v.data)).digest("hex") === v.sha512);
}
const x = (priv, pub) => diffieHellman({
  privateKey: createPrivateKey({ key: Buffer.concat([h("302e020100300506032b656e04220420"), h(priv)]), format: "der", type: "pkcs8" }),
  publicKey: createPublicKey({ key: Buffer.concat([h("302a300506032b656e032100"), h(pub)]), format: "der", type: "spki" }),
}).toString("hex");
for (const v of d.x25519) check(v.name, x(v.scalar, v.u) === v.output);
check("RFC 7748 6.1", x(d.x25519Dh.alicePrivate, d.x25519Dh.bobPublic) === d.x25519Dh.shared);
for (const v of d.ed25519) {
  const key = createPublicKey({ key: { kty: "OKP", crv: "Ed25519", x: b64u(h(v.public)) }, format: "jwk" });
  check(v.name, verify(null, h(v.message), key, h(v.signature)));
}
process.exit(ok ? 0 : 1);
