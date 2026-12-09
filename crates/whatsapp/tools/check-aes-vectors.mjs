// Checks remembered AES test vectors against Node's OpenSSL before they go into the Rust fixture.
import { createCipheriv } from "node:crypto";
const h = (s) => Buffer.from(s, "hex");
const gcm = [
  { name: "GCM spec test case 13", key: "0".repeat(64), iv: "0".repeat(24), plaintext: "", aad: "", ciphertext: "", tag: "530f8afbc74536b9a963b4f1c4cb738b" },
  { name: "GCM spec test case 14", key: "0".repeat(64), iv: "0".repeat(24), plaintext: "0".repeat(32), aad: "", ciphertext: "cea7403d4d606b6e074ec5d3baf39d18", tag: "d0d1c8a799996bf0265b98b5d48ab919" },
  { name: "GCM spec test case 15", key: "feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308", iv: "cafebabefacedbaddecaf888",
    plaintext: "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b391aafd255", aad: "",
    ciphertext: "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662898015ad", tag: "b094dac5d93471bdec1a502270e3cc6c" },
  { name: "GCM spec test case 16", key: "feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308", iv: "cafebabefacedbaddecaf888",
    plaintext: "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39", aad: "feedfacedeadbeeffeedfacedeadbeefabaddad2",
    ciphertext: "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662", tag: "76fc6ece0f4e1768cddf8853bb2d551b" },
];
let ok = true;
for (const v of gcm) {
  const c = createCipheriv("aes-256-gcm", h(v.key), h(v.iv));
  c.setAAD(h(v.aad));
  const out = Buffer.concat([c.update(h(v.plaintext)), c.final()]).toString("hex");
  const tag = c.getAuthTag().toString("hex");
  const good = out === v.ciphertext && tag === v.tag;
  ok &&= good;
  console.log(v.name, good ? "ok" : `MISMATCH ${out} ${tag}`);
}
const key256 = "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4";
const plain = "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e5130c81c46a35ce411e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710";
const blocks = [
  { name: "SP 800-38A F.2.5 CBC-AES256.Encrypt", mode: "aes-256-cbc", iv: "000102030405060708090a0b0c0d0e0f",
    ciphertext: "f58c4c04d6e5f1ba779eabfb5f7bfbd69cfc4e967edb808d679f777bc6702c7d39f23369a9d9bacfa530e26304231461b2eb05e2c39be9fcda6c19078c6a9d1b" },
  { name: "SP 800-38A F.5.5 CTR-AES256.Encrypt", mode: "aes-256-ctr", iv: "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff",
    ciphertext: "601ec313775789a5b7a7f504bbf3d228f443e3ca4d62b59aca84e990cacaf5c52b0930daa23de94ce87017ba2d84988ddfc9c58db67aada613c2dd08457941a6" },
];
for (const v of blocks) {
  const c = createCipheriv(v.mode, h(key256), h(v.iv));
  c.setAutoPadding(false);
  const out = Buffer.concat([c.update(h(plain)), c.final()]).toString("hex");
  const good = out === v.ciphertext;
  ok &&= good;
  console.log(v.name, good ? "ok" : `MISMATCH ${out}`);
}
process.exit(ok ? 0 : 1);
