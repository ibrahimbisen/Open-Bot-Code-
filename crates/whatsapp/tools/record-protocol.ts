// biome-ignore-all lint: fixture recorder script, run by hand with bun.
// Records tests/fixtures/protocol.json from the REAL TypeScript (the Baileys fork in packages/whatsapp/vendor):
// binary node codec, noise symmetric state, client payloads, pairing QR and code, pair-success handling, creds JSON.
// No network: everything here is local computation with fixed inputs.
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/whatsapp/tools/record-protocol.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { deflateSync } from "node:zlib";
import {
  BufferJSON,
  Browsers,
  buildPairingQRData,
  bytesToCrockford,
  configureSuccessfulPairing,
  Curve,
  decodeBinaryNode,
  derivePairingCodeKey,
  encodeBinaryNode,
  generateLoginNode,
  generateRegistrationNode,
  initAuthCreds,
  makeNoiseHandler,
  NOISE_WA_HEADER,
  proto,
  type BinaryNode,
} from "../../../packages/whatsapp/vendor/baileys/src/index";
import { publicKeyOf, sign } from "../../../packages/whatsapp/src/signal/curve";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const hex = (b: Uint8Array) => Buffer.from(b).toString("hex");
const fromHex = (s: string) => Buffer.from(s, "hex");
const silent: any = { level: "silent", child: () => silent, trace() {}, debug() {}, info() {}, warn() {}, error() {} };

function nodeJson(node: BinaryNode): any {
  const content = node.content;
  return {
    tag: node.tag,
    attrs: Object.entries(node.attrs ?? {}).map(([k, v]) => [k, v]),
    content:
      content === undefined
        ? null
        : typeof content === "string"
          ? { text: content }
          : content instanceof Uint8Array
            ? { bytes: hex(content) }
            : { nodes: (content as BinaryNode[]).map(nodeJson) },
  };
}

// 1. Binary codec.
const bigBytes = Buffer.alloc(300, 7);
const hugeBytes = Buffer.alloc(4_000, 3);
const nodes: BinaryNode[] = [
  { tag: "iq", attrs: { id: "1234.5678-1", to: "s.whatsapp.net", type: "get", xmlns: "w:p" }, content: [{ tag: "ping", attrs: {} }] },
  { tag: "message", attrs: { to: "15550001111@s.whatsapp.net", id: "3EB0ABCDEF0123456789", type: "text" }, content: [{ tag: "enc", attrs: { v: "2", type: "pkmsg" }, content: Buffer.from([1, 2, 3, 255]) }] },
  { tag: "receipt", attrs: { id: "ABC", from: "15550001111:7@s.whatsapp.net", participant: "999888777666555@lid", t: "1700000000" } },
  { tag: "x", attrs: { a: "12345678901234567890", b: "ABCDEF0123", c: "abcdef", d: "1.2-3", e: "", f: "hosted:99@hosted", g: "123:99@hosted.lid", h: "120363000000000000@g.us" }, content: "status@broadcast" },
  { tag: "y", attrs: { k: "user_1:2@s.whatsapp.net", l: "nope@", m: "@s.whatsapp.net", n: "ü日本" }, content: bigBytes },
  { tag: "z", attrs: {}, content: hugeBytes },
  { tag: "list", attrs: {}, content: Array.from({ length: 300 }, (_, i) => ({ tag: "item", attrs: { i: String(i) } })) },
  { tag: "empty", attrs: {}, content: [] },
  { tag: "custom-tag-not-a-token", attrs: { "custom-key": "custom value" }, content: "free text that is not a token" },
];
const codec = nodes.map((node) => {
  const encoded = encodeBinaryNode(node);
  return { node: nodeJson(node), encoded: hex(encoded) };
});
const decoded = [];
for (const item of codec) {
  try {
    decoded.push(nodeJson(await decodeBinaryNode(fromHex(item.encoded))));
  } catch (error) {
    decoded.push({ error: (error as Error).message });
  }
}
const compressedSource = encodeBinaryNode(nodes[1]!).subarray(1);
const compressed = Buffer.concat([Buffer.from([2]), deflateSync(compressedSource)]);
const compressedDecoded = nodeJson(await decodeBinaryNode(compressed));

// 2. Noise symmetric state.
const ephemeral = { private: fromHex("a8".repeat(32)), public: Buffer.from(publicKeyOf(fromHex("a8".repeat(32)))) };
const routing = fromHex("0801120a08");
const noise = makeNoiseHandler({ keyPair: ephemeral, NOISE_HEADER: NOISE_WA_HEADER, logger: silent, routingInfo: routing });
const noiseSteps: any[] = [];
noiseSteps.push({ op: "authenticate", data: "0102" });
noise.authenticate(fromHex("0102"));
noiseSteps.push({ op: "mix", data: "11".repeat(32) });
noise.mixIntoKey(fromHex("11".repeat(32)));
for (const text of ["", "00", "68656c6c6f"]) {
  noiseSteps.push({ op: "encrypt", data: text, out: hex(noise.encrypt(fromHex(text))) });
}
noiseSteps.push({ op: "mix", data: "22".repeat(32) });
noise.mixIntoKey(fromHex("22".repeat(32)));
noiseSteps.push({ op: "encrypt", data: "abcdef", out: hex(noise.encrypt(fromHex("abcdef"))) });
await noise.finishInit();
const frames = [noise.encodeFrame(fromHex("010203")), noise.encodeFrame(fromHex("")), noise.encodeFrame(Buffer.alloc(1000, 5))];
const noiseFixture = {
  ephemeralPrivate: hex(ephemeral.private),
  routingInfo: hex(routing),
  steps: noiseSteps,
  frames: frames.map(hex),
};

// 3. Client payloads.
const fixedKey = (byte: string) => {
  const priv = fromHex(byte.repeat(32));
  return { private: priv, public: Buffer.from(publicKeyOf(priv)) };
};
const identity = fixedKey("31");
const signedPre = { keyPair: fixedKey("32"), signature: Buffer.alloc(64, 9), keyId: 1 };
const config: any = {
  version: [2, 3000, 1023223821],
  browser: Browsers.macOS("CodeBot"),
  syncFullHistory: false,
  countryCode: "US",
};
const loginPayload = hex(proto.ClientPayload.encode(generateLoginNode("15550001111:7@s.whatsapp.net", config)).finish());
const registrationPayload = hex(
  proto.ClientPayload.encode(
    generateRegistrationNode({ registrationId: 0x1234, signedPreKey: signedPre, signedIdentityKey: identity } as any, config),
  ).finish(),
);
const chromeConfig = { ...config, browser: Browsers.macOS("Chrome") };
const registrationChrome = hex(
  proto.ClientPayload.encode(
    generateRegistrationNode({ registrationId: 77, signedPreKey: signedPre, signedIdentityKey: identity } as any, chromeConfig),
  ).finish(),
);

// 4. Pairing QR and code.
const qr = buildPairingQRData("2@abc,def", "bm9pc2U=", "aWRlbnRpdHk=", "YWR2", Browsers.macOS("CodeBot"));
const qrChrome = buildPairingQRData("2@abc", "bm9pc2U=", "aWRlbnRpdHk=", "YWR2", Browsers.macOS("Chrome"));
const crockford = bytesToCrockford(fromHex("0123456789"));
const pairingKey = hex(await derivePairingCodeKey("ABCD1234", fromHex("55".repeat(32))));

// 5. pair-success: a fake phone account signs this device's identity.
const accountKey = fixedKey("41");
const advSecret = Buffer.alloc(32, 0x42);
const deviceDetails = proto.ADVDeviceIdentity.encode({ rawId: 1234, timestamp: 1700000000, keyIndex: 3 }).finish();
const accountSignature = sign(accountKey.private, Buffer.concat([Buffer.from([6, 0]), deviceDetails, identity.public]));
const signedIdentity = proto.ADVSignedDeviceIdentity.encode({
  details: deviceDetails,
  accountSignatureKey: accountKey.public,
  accountSignature,
}).finish();
const hmac = require("node:crypto").createHmac("sha256", advSecret).update(signedIdentity).digest();
const identityHmac = proto.ADVSignedDeviceIdentityHMAC.encode({ details: signedIdentity, hmac }).finish();
const stanza: BinaryNode = {
  tag: "iq",
  attrs: { id: "pair-1", type: "set", from: "s.whatsapp.net", t: "1700000000" },
  content: [
    {
      tag: "pair-success",
      attrs: {},
      content: [
        { tag: "device-identity", attrs: {}, content: identityHmac },
        { tag: "platform", attrs: { name: "android" } },
        { tag: "device", attrs: { jid: "15550001111:7@s.whatsapp.net", lid: "999888777666555:7@lid" } },
        { tag: "biz", attrs: { name: "Shop" } },
      ],
    },
  ],
};
const { reply, creds: pairCreds } = configureSuccessfulPairing(stanza, {
  advSecretKey: advSecret.toString("base64"),
  signedIdentityKey: identity,
  signalIdentities: [],
});
const replyIdentity = (reply.content as BinaryNode[])[0]!.content as BinaryNode[];
const pairSuccess = {
  identityPrivate: hex(identity.private),
  advSecretKey: advSecret.toString("base64"),
  stanza: hex(encodeBinaryNode(stanza)),
  me: pairCreds.me,
  platform: pairCreds.platform,
  keyIndex: replyIdentity[0]!.attrs["key-index"],
  replyIdentity: hex(replyIdentity[0]!.content as Uint8Array),
  account: JSON.parse(JSON.stringify(pairCreds.account)),
  signalIdentity: JSON.parse(JSON.stringify(pairCreds.signalIdentities![0], BufferJSON.replacer)),
  badHmacStanza: hex(
    encodeBinaryNode({
      ...stanza,
      content: [
        {
          tag: "pair-success",
          attrs: {},
          content: [
            { tag: "device-identity", attrs: {}, content: proto.ADVSignedDeviceIdentityHMAC.encode({ details: signedIdentity, hmac: Buffer.alloc(32) }).finish() },
            { tag: "device", attrs: { jid: "15550001111:7@s.whatsapp.net", lid: "999888777666555:7@lid" } },
          ],
        },
      ],
    }),
  ),
};

// 6. Creds JSON as the TypeScript store writes it.
const creds = initAuthCreds();
creds.me = { id: "15550001111:7@s.whatsapp.net", name: "Test", lid: "999888777666555:7@lid" };
creds.account = proto.ADVSignedDeviceIdentity.decode(signedIdentity);
creds.routingInfo = routing;
const credsJson = JSON.stringify(creds, BufferJSON.replacer);

writeFileSync(
  join(out, "protocol.json"),
  `${JSON.stringify(
    {
      codec,
      decoded,
      compressed: { frame: hex(compressed), decoded: compressedDecoded },
      noise: noiseFixture,
      payloads: { login: loginPayload, registration: registrationPayload, registrationChrome, identityPrivate: hex(identity.private), signedPrePrivate: hex(signedPre.keyPair.private) },
      pairing: { qr, qrChrome, crockford, pairingKey },
      pairSuccess,
      credsJson,
    },
    null,
    1,
  )}\n`,
);
console.log("wrote protocol.json");
