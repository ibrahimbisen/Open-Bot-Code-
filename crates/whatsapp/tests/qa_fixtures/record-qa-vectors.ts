// biome-ignore-all lint: QA fixture recorder script, run by hand with bun.
// QA-MSG: differential vectors from the REAL TypeScript (the Baileys fork in packages/whatsapp/vendor and the
// CodeBot WhatsApp app layer in src/backend/messaging/whatsapp). Seeded random inputs, so the file is stable.
// Replayed by tests/qa_baileys_differential.rs. No network: local computation only (encryptedStream writes a temp file).
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/whatsapp/tests/qa_fixtures/record-qa-vectors.ts
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { deflateSync } from "node:zlib";
import {
  type BinaryNode,
  decodeBinaryNode,
  encodeBinaryNode,
  encryptedStream,
  generateParticipantHashV2,
  getMediaKeys,
  jidDecode,
  jidEncode,
  jidNormalizedUser,
  proto,
  unpadRandomMax16,
} from "../../../../packages/whatsapp/vendor/baileys/src/index";
import { DOUBLE_BYTE_TOKENS, SINGLE_BYTE_TOKENS } from "../../../../packages/whatsapp/vendor/baileys/src/WABinary/constants";
import {
  maskedNumber,
  userPart,
  whatsAppDirectChat,
  whatsAppMention,
} from "../../../../src/backend/messaging/whatsapp/whatsapp-number";
import { whatsAppChunks, whatsAppText } from "../../../../src/backend/messaging/whatsapp/whatsapp-render";
import { whatsAppNumberForms } from "../../../../src/backend/messaging/whatsapp/whatsapp-senders";
import { backoffDelay, closeDecision } from "../../../../src/backend/messaging/whatsapp/whatsapp-session";

const out = dirname(fileURLToPath(import.meta.url));
const hex = (b: Uint8Array) => Buffer.from(b).toString("hex");

// mulberry32: a small seeded PRNG so the vectors do not change between runs.
let seed = 0x5eed_0a11;
const rand = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = seed;
  t = Math.imul(t ^ (t >>> 15), t | 1);
  t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const bytes = (n: number) => Buffer.from(Array.from({ length: n }, () => int(256)));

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

// ---------------------------------------------------------------- 1. binary codec
const tokens = [...SINGLE_BYTE_TOKENS.filter((t) => t), ...DOUBLE_BYTE_TOKENS.flat()];
const nibbleChars = "0123456789-.";
const hexUpper = "0123456789ABCDEF";
const servers = ["s.whatsapp.net", "lid", "g.us", "hosted", "hosted.lid", "broadcast", "c.us", "newsletter", "call", "bot", "example.com"];
const jid = () => {
  const user = pick(["", "15550001111", "999888777666555", "120363000000000000", "user", "a.b", "0"]);
  const agent = pick(["", "", "_1", "_0", "_128", "_x", "_"]);
  const device = pick(["", "", ":7", ":0", ":99", ":255", ":256", ":", ":x"]);
  return `${user}${agent}${device}@${pick(servers)}`;
};
const textOf = (): string => {
  switch (int(12)) {
    case 0:
      return pick(tokens);
    case 1:
      return Array.from({ length: 1 + int(int(2) ? 12 : 130) }, () => pick(nibbleChars)).join("");
    case 2:
      return Array.from({ length: 1 + int(int(2) ? 12 : 130) }, () => pick(hexUpper)).join("");
    case 3:
      return Array.from({ length: 1 + int(12) }, () => pick("0123456789abcdef")).join("");
    case 4:
    case 5:
      return jid();
    case 6:
      return "";
    case 7:
      return pick(["ü日本", "😀 emoji", "a\u0000b", "line\nbreak", "😀é", "x".repeat(255), "y".repeat(256), "z".repeat(1000)]);
    case 8:
      return `${pick(tokens)}${pick(["", "x", "1", "@"])}`;
    default:
      return Array.from({ length: 1 + int(20) }, () => pick("abcdefghijklmnopqrstuvwxyz-_ .:@0123456789")).join("");
  }
};
const keyOf = () => (int(2) ? pick(tokens) : Array.from({ length: 1 + int(8) }, () => pick("abcdefghijklmnopqrstuvwxyz-")).join(""));
const BAD_KEYS = new Set(["__proto__", "constructor", "toString", "valueOf", "hasOwnProperty"]);
function randomNode(depth: number): BinaryNode {
  let tag = textOf();
  if (!tag) tag = "t";
  const attrs: Record<string, string> = {};
  for (let i = int(5); i > 0; i--) {
    const key = keyOf();
    if (!BAD_KEYS.has(key)) attrs[key] = textOf();
  }
  let content: BinaryNode["content"];
  switch (int(depth > 2 ? 3 : 5)) {
    case 0:
      content = undefined;
      break;
    case 1:
      content = textOf();
      break;
    case 2:
      content = bytes(pick([0, 1, 31, 255, 256, 300]));
      break;
    case 3:
      content = Array.from({ length: int(4) }, () => randomNode(depth + 1));
      break;
    default:
      content = depth === 0 && int(10) === 0 ? Array.from({ length: 256 + int(3) }, () => ({ tag: "i", attrs: {} })) : [];
  }
  return { tag, attrs, content };
}

async function decodeJson(frame: Buffer) {
  try {
    const node = await decodeBinaryNode(frame);
    const keys = Object.keys(node.attrs);
    if (keys.some((k) => BAD_KEYS.has(k))) return { skip: true };
    return { node: nodeJson(node) };
  } catch (error) {
    return { error: (error as Error).message };
  }
}

const codec: any[] = [];
for (let i = 0; i < 1500; i++) {
  const node = randomNode(0);
  let encoded: Buffer | null = null;
  let encodeError: string | null = null;
  try {
    encoded = encodeBinaryNode(node);
  } catch (error) {
    encodeError = (error as Error).message;
  }
  codec.push({
    node: nodeJson(node),
    encoded: encoded ? hex(encoded) : null,
    encodeError,
    decoded: encoded ? await decodeJson(encoded) : null,
  });
}

// Damaged frames: truncated, flipped bytes, and random bytes after a valid list header.
const damaged: any[] = [];
for (let i = 0; i < 1500; i++) {
  const base = Buffer.from(codec[int(codec.length)].encoded ?? "00f80103", "hex");
  let frame: Buffer;
  switch (int(4)) {
    case 0:
      frame = base.subarray(0, 1 + int(base.length));
      break;
    case 1: {
      frame = Buffer.from(base);
      for (let k = 1 + int(3); k > 0; k--) frame[1 + int(frame.length - 1)] = int(256);
      break;
    }
    case 2:
      frame = Buffer.concat([Buffer.from([0, 248, 1 + int(6)]), bytes(int(40))]);
      break;
    default:
      frame = Buffer.concat([Buffer.from([0]), bytes(1 + int(30))]);
  }
  const result = await decodeJson(frame);
  if (!("skip" in result)) damaged.push({ frame: hex(frame), ...result });
}

// Compressed frames (flag 2, zlib).
const compressed: any[] = [];
for (let i = 0; i < 40; i++) {
  const node = randomNode(0);
  const plain = encodeBinaryNode(node).subarray(1);
  const frame = Buffer.concat([Buffer.from([2]), deflateSync(plain)]);
  compressed.push({ frame: hex(frame), ...(await decodeJson(frame)) });
}

// ---------------------------------------------------------------- 2. JIDs
const jids: any[] = [];
const jidInputs = [
  ...Array.from({ length: 400 }, jid),
  "", "@", "a@", "@b", "a@b@c", "1:2:3@s.whatsapp.net", "1_2_3@s.whatsapp.net", "1_2:3_4@lid", "1: 2@s.whatsapp.net",
  "1:007@s.whatsapp.net", "1:1e2@s.whatsapp.net", "1:0x10@s.whatsapp.net", "1:-1@s.whatsapp.net", "1:4294967297@s.whatsapp.net",
  "1_ 7@s.whatsapp.net", "1_+5@s.whatsapp.net", "1_007@s.whatsapp.net", "1_4294967296@s.whatsapp.net",
];
for (const input of jidInputs) {
  const d = jidDecode(input);
  jids.push({
    input,
    decoded: d
      ? {
          user: d.user,
          server: d.server,
          domainType: Number.isNaN(d.domainType) ? "NaN" : d.domainType,
          device: d.device === undefined ? null : Number.isNaN(d.device) ? "NaN" : d.device,
        }
      : null,
    normalized: jidNormalizedUser(input),
    encodedNode: (() => {
      try {
        return hex(encodeBinaryNode({ tag: "x", attrs: { j: input } }));
      } catch (error) {
        return { error: (error as Error).message };
      }
    })(),
  });
}
const encodes = [
  ["u", "s.whatsapp.net", undefined, undefined],
  ["u", "lid", 3, undefined],
  ["u", "lid", 0, 0],
  ["u", "s.whatsapp.net", 2, 5],
  ["", "g.us", undefined, undefined],
].map(([user, server, device, agent]) => ({ user, server, device: device ?? null, agent: agent ?? null, out: jidEncode(user as any, server as any, device as any, agent as any) }));

// ---------------------------------------------------------------- 3. padding, participant hash
const unpad: any[] = [];
for (let i = 0; i < 200; i++) {
  const input = bytes(int(20));
  try {
    unpad.push({ input: hex(input), out: hex(unpadRandomMax16(input)) });
  } catch (error) {
    unpad.push({ input: hex(input), error: (error as Error).message });
  }
}
const participantHashes = Array.from({ length: 50 }, () => {
  const list = Array.from({ length: int(6) }, () => jid());
  return { participants: [...list], hash: generateParticipantHashV2([...list]) };
});

// ---------------------------------------------------------------- 4. media
const mediaKinds = ["image", "video", "audio", "document", "sticker"] as const;
const mediaKeys: any[] = [];
for (const kind of mediaKinds) {
  const key = bytes(32);
  const k = await getMediaKeys(key, kind);
  mediaKeys.push({ kind, mediaKey: hex(key), iv: hex(k.iv), cipherKey: hex(k.cipherKey), macKey: hex(k.macKey) });
}
const silent: any = { level: "silent", child: () => silent, trace() {}, debug() {}, info() {}, warn() {}, error() {} };
const media: any[] = [];
for (const [kind, size] of [["image", 0], ["document", 1], ["document", 15], ["document", 16], ["image", 17], ["video", 4096], ["audio", 70_001]] as const) {
  const plain = bytes(size);
  const result = await encryptedStream(plain, kind, { logger: silent });
  const enc = readFileSync(result.encFilePath);
  rmSync(result.encFilePath, { force: true });
  media.push({
    kind,
    plain: hex(plain),
    mediaKey: hex(result.mediaKey),
    enc: hex(enc),
    fileSha256: hex(result.fileSha256),
    fileEncSha256: hex(result.fileEncSha256),
    fileLength: result.fileLength,
  });
}

// ---------------------------------------------------------------- 5. message protos (protobufjs encode)
const protoMessages = [
  { text: "hello", mentions: [] as string[] },
  { text: "hi @15550001111", mentions: ["15550001111@s.whatsapp.net"] },
  { text: "", mentions: [] as string[] },
  { text: "ü日本😀\n*bold*", mentions: ["1@lid", "2@lid"] },
].map(({ text, mentions }) => {
  const message: any = { extendedTextMessage: { text } };
  if (mentions.length) message.extendedTextMessage.contextInfo = { mentionedJid: mentions };
  return { text, mentions, encoded: hex(proto.Message.encode(message).finish()) };
});
const protoKey = { remoteJid: "15550001111@s.whatsapp.net", fromMe: true, id: "3EB0ABCDEF0123456789" };
const protoEdit = hex(
  proto.Message.encode({
    protocolMessage: { key: protoKey, type: proto.Message.ProtocolMessage.Type.MESSAGE_EDIT, editedMessage: { conversation: "new text" }, timestampMs: 1_700_000_000_123 },
  }).finish(),
);
const protoDelete = hex(proto.Message.encode({ protocolMessage: { key: protoKey, type: proto.Message.ProtocolMessage.Type.REVOKE } }).finish());
const protoReact = hex(proto.Message.encode({ reactionMessage: { key: protoKey, text: "👍", senderTimestampMs: 1_700_000_000_456 } }).finish());

// ---------------------------------------------------------------- 6. app layer: render and numbers
const mdPieces = ["*", "**", "_", "__", "~~", "~", "`", "```", "# ", "## ", "#", "[", "](", "]", "(", ")", "a", "b", "word", " ", "  ", "\n", "\t", " ", "　", "é", "日本", "😀", "http://x.y/z", "+ ", "- ", "* ", "\\", "1.", ">", "|", "\r", "Ω", "_x_", "**b**"];
const renders: any[] = [];
for (let i = 0; i < 4000; i++) {
  const input = Array.from({ length: int(25) }, () => pick(mdPieces)).join("");
  renders.push({ input, out: whatsAppText(input) });
}
const chunks: any[] = [];
for (let i = 0; i < 25; i++) {
  const words = Array.from({ length: 600 + int(1500) }, () => pick([...mdPieces, "lorem", "ipsum", "dolor", "\n\n", "```\ncode\n```"])).join("");
  chunks.push({ input: words, out: whatsAppChunks(words) });
}
const numberInputs = [
  ...Array.from({ length: 300 }, () => Array.from({ length: int(16) }, () => pick("0123456789@:._-+ 9g.us5")).join("")),
  "", "1", "1234", "12345", "+15550001111", "15550001111@s.whatsapp.net", "15550001111:7@s.whatsapp.net", "120363@g.us", "abc@lid",
  "5511987654321", "551187654321", "5511912345678", "551196543210", "5501987654321", "55119876543210", "😀😀😀😀😀", "1😀23",
];
const numbers = numberInputs.map((input) => ({
  input,
  masked: maskedNumber(input),
  userPart: userPart(input),
  directChat: whatsAppDirectChat(input),
  mention: whatsAppMention(input),
  forms: whatsAppNumberForms(input),
}));
const base64Inputs = [
  ...Array.from({ length: 300 }, () => Array.from({ length: int(24) }, () => pick("ABCDEFabcdef0123456789+/-_= \n.%")).join("")),
  "", "AA==", "AAA=", "A", "AB", "ABC", "ABCD", "QUJD=REVG", "QU JD", "QUJD\nREVG", "Zm9v_-8", "=QUJD",
];
const base64 = base64Inputs.map((input) => ({ input, out: hex(Buffer.from(input, "base64")) }));

// ---------------------------------------------------------------- 7. session: close decisions and backoff
const closeDecisions: any[] = [];
for (const code of [null, 0, 401, 403, 408, 411, 428, 440, 500, 503, 515, 1000]) {
  for (const pairing of [false, true]) {
    for (const restartedOnce of [false, true]) {
      for (const codeShown of [false, true]) {
        closeDecisions.push({ code, pairing, restartedOnce, codeShown, out: closeDecision(code ?? undefined, pairing, restartedOnce, codeShown) });
      }
    }
  }
}
const backoffs: any[] = [];
for (let attempt = 0; attempt < 16; attempt++) {
  for (const r of [0, 0.25, 0.5, 0.999999]) backoffs.push({ attempt, random: r, out: backoffDelay(attempt, () => r) });
}

writeFileSync(
  join(out, "qa-vectors.json"),
  `${JSON.stringify({ codec, damaged, compressed, jids, encodes, unpad, participantHashes, mediaKeys, media, protoMessages, protoEdit, protoDelete, protoReact, renders, chunks, numbers, base64, closeDecisions, backoffs })}\n`,
);
console.log(`wrote qa-vectors.json: codec ${codec.length}, damaged ${damaged.length}, renders ${renders.length}`);
