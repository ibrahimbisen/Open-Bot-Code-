// Records the REAL TS `compactScreenshot` (src/main/agent-image-fit.ts, Electron nativeImage) for the Rust conformance test
// (tests/compact.rs). Test PNGs are generated here (synthetic pixels, no screen capture) and written to tests/fixtures/png/.
// The TS file is bundled with bun and run inside Electron (main process, no window). Output: golden-compact.json.
// Run from the repo root: bun crates/remote/tests/golden/record-compact.mjs
import { spawnSync } from "node:child_process";
import { rmSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { crc32, deflateSync } from "node:zlib";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "../../../..");
const pngDir = resolve(here, "../fixtures/png");
mkdirSync(pngDir, { recursive: true });

const chunk = (type, data) => {
  const head = Buffer.alloc(8);
  head.writeUInt32BE(data.length, 0);
  head.write(type, 4, "latin1");
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), data])) >>> 0, 0);
  return Buffer.concat([head, data, crc]);
};
const SIG = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
function png(width, height, colorType, bitDepth, rowBytes, pixel, extra = []) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = bitDepth;
  ihdr[9] = colorType;
  const raw = Buffer.alloc((rowBytes + 1) * height);
  for (let y = 0; y < height; y++) pixel(y, raw.subarray(y * (rowBytes + 1) + 1, (y + 1) * (rowBytes + 1)));
  return Buffer.concat([SIG, chunk("IHDR", ihdr), ...extra, chunk("IDAT", deflateSync(raw, { level: 9 })), chunk("IEND", Buffer.alloc(0))]);
}
let seed = 12345;
const rnd = () => ((seed = (Math.imul(seed, 1103515245) + 12345) >>> 0) >>> 16) & 0xff;

const cases = {
  // noisy "photo": PNG over 196,608 bytes so it is also over the tap threshold (262,144 base64 characters)
  "noise-rgb-300x250": png(300, 250, 2, 8, 900, (y, row) => {
    for (let x = 0; x < 300; x++) {
      row[x * 3] = (x * 255 / 300 + rnd() / 4) & 0xff;
      row[x * 3 + 1] = (y * 255 / 250 + rnd() / 4) & 0xff;
      row[x * 3 + 2] = rnd();
    }
  }),
  "gradient-rgb-120x80": png(120, 80, 2, 8, 360, (y, row) => {
    for (let x = 0; x < 120; x++) {
      row[x * 3] = x * 2;
      row[x * 3 + 1] = y * 3;
      row[x * 3 + 2] = (x + y) * 2;
    }
  }),
  "alpha-rgba-64x64": png(64, 64, 6, 8, 256, (y, row) => {
    for (let x = 0; x < 64; x++) {
      row[x * 4] = 200;
      row[x * 4 + 1] = x * 4;
      row[x * 4 + 2] = rnd();
      row[x * 4 + 3] = x < 32 ? 255 : y < 32 ? 0 : 128;
    }
  }),
  "gray-50x50": png(50, 50, 0, 8, 50, (y, row) => {
    for (let x = 0; x < 50; x++) row[x] = (x * 5 + y * 3 + (rnd() >> 4)) & 0xff;
  }),
  "gray-alpha-40x40": png(40, 40, 4, 8, 80, (y, row) => {
    for (let x = 0; x < 40; x++) {
      row[x * 2] = x * 6;
      row[x * 2 + 1] = 255 - y * 4;
    }
  }),
  "rgb16-32x32": png(32, 32, 2, 16, 192, (y, row) => {
    for (let x = 0; x < 32; x++) {
      row.writeUInt16BE(x * 2000, x * 6);
      row.writeUInt16BE(y * 2000, x * 6 + 2);
      row.writeUInt16BE((x + y) * 1000, x * 6 + 4);
    }
  }),
  "palette-48x48": png(
    48, 48, 3, 8, 48,
    (y, row) => {
      for (let x = 0; x < 48; x++) row[x] = ((x >> 3) + (y >> 3)) % 4;
    },
    [chunk("PLTE", Buffer.from([255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0]))],
  ),
  // flat colour: the PNG is tiny, the JPEG is bigger -> TS returns null
  "flat-64x64": png(64, 64, 2, 8, 192, (_y, row) => row.fill(90)),
};
const corrupt = Buffer.from(cases["gradient-rgb-120x80"]);
for (let i = 60; i < Math.min(corrupt.length - 20, 200); i++) corrupt[i] ^= 0x5a; // damage the compressed data
cases["corrupt-data"] = corrupt;
cases["truncated-header"] = cases["gradient-rgb-120x80"].subarray(0, 20);
cases["not-png-jpeg-magic"] = Buffer.from([0xff, 0xd8, 0xff, 0xe0, ...new Array(40).fill(1)]);
const huge = Buffer.from(cases["flat-64x64"]);
huge.writeUInt32BE(20000, 16);
huge.writeUInt32BE(20000, 20); // header claims 400,000,000 pixels
cases["too-many-pixels-header"] = huge;

for (const [name, bytes] of Object.entries(cases)) if (!name.startsWith("corrupt") && !name.startsWith("trunc") && !name.startsWith("not-") && !name.startsWith("too-")) writeFileSync(join(pngDir, `${name}.png`), bytes);
writeFileSync(join(pngDir, "corrupt-data.png"), cases["corrupt-data"]);
writeFileSync(join(pngDir, "truncated-header.png"), cases["truncated-header"]);
writeFileSync(join(pngDir, "not-png-jpeg-magic.bin"), cases["not-png-jpeg-magic"]);
writeFileSync(join(pngDir, "too-many-pixels-header.png"), cases["too-many-pixels-header"]);

const work = mkdtempSync(join(tmpdir(), "compact-golden-"));
const built = spawnSync("bun", ["build", join(root, "src/main/agent-image-fit.ts"), "--target=node", "--format=cjs", "--external", "electron", "--outfile", join(work, "fit.cjs")], { cwd: root, encoding: "utf8" });
if (built.status !== 0) throw new Error(built.stderr);
writeFileSync(
  join(work, "main.cjs"),
  `const { app, nativeImage } = require("electron");
const fs = require("node:fs");
const { compactScreenshot } = require(${JSON.stringify(join(work, "fit.cjs"))});
app.dock?.hide?.();
app.whenReady().then(async () => {
  const dir = ${JSON.stringify(pngDir)};
  const files = JSON.parse(process.env.CASES);
  const out = {};
  for (const [name, file] of Object.entries(files)) {
    const bytes = fs.readFileSync(dir + "/" + file);
    const jpeg = compactScreenshot(bytes);
    if (!jpeg) { out[name] = { pngBytes: bytes.length, jpeg: null }; continue; }
    const image = nativeImage.createFromBuffer(jpeg);
    const size = image.getSize();
    const bitmap = image.toBitmap();
    const mean = [0, 0, 0];
    for (let i = 0; i + 3 < bitmap.length; i += 4) { mean[0] += bitmap[i + 2]; mean[1] += bitmap[i + 1]; mean[2] += bitmap[i]; }
    const pixels = bitmap.length / 4;
    // JPEG SOF0/2 header: precision, height, width
    let sof = null;
    for (let o = 2; o + 9 < jpeg.length; ) {
      if (jpeg[o] !== 0xff) { o++; continue; }
      const m = jpeg[o + 1];
      if (m === 0xc0 || m === 0xc2) { sof = { height: jpeg.readUInt16BE(o + 5), width: jpeg.readUInt16BE(o + 7) }; break; }
      o += 2 + jpeg.readUInt16BE(o + 2);
    }
    out[name] = { pngBytes: bytes.length, jpeg: { bytes: jpeg.length, sof, decodedSize: size, mean: mean.map((v) => v / pixels), startsWithSoi: jpeg[0] === 0xff && jpeg[1] === 0xd8 } };
  }
  const { throughTap } = require(${JSON.stringify(join(work, "tap.cjs"))});
  const tapOut = {};
  const pad = (b) => Buffer.concat([b, Buffer.alloc(200000)]); // trailing bytes after IEND, only to pass the size threshold
  const answerOf = (png) => JSON.stringify({ ok: true, result: { content: [{ type: "image", mimeType: "image/png", data: png.toString("base64") }, { type: "text", text: "shot" }], structuredContent: { w: 1 } } }) + "\\n";
  const tapCases = { "noise-rgb-300x250": fs.readFileSync(dir + "/noise-rgb-300x250.png"), "corrupt-data-padded": pad(fs.readFileSync(dir + "/corrupt-data.png")) };
  for (const [name, png] of Object.entries(tapCases)) {
    const dir2 = fs.mkdtempSync(require("node:os").tmpdir() + "/tapc-");
    const line = await throughTap(dir2, answerOf(png));
    const parsed = JSON.parse(line);
    const item = parsed.result.content[0];
    let jpeg = null;
    if (item.mimeType === "image/jpeg") {
      const raw = Buffer.from(item.data, "base64");
      const size = nativeImage.createFromBuffer(raw).getSize();
      jpeg = { bytes: raw.length, decodedSize: size, startsWithSoi: raw[0] === 0xff && raw[1] === 0xd8 };
      item.data = "<jpeg>";
    } else if (item.data === png.toString("base64")) item.data = "<png>"; // the same PNG, handed on
    tapOut[name] = { answerBase64Chars: Buffer.from(png).toString("base64").length, line: JSON.stringify(parsed) + "\\n", unchanged: line === answerOf(png), jpeg };
  }
  out.__tap = tapOut;
  process.stdout.write("RESULT" + JSON.stringify(out) + "\\n");
  app.quit();
});
`,
);
const tapEntry = join(here, ".tap-entry.tmp.ts"); // temporary, so `effect` resolves from the repo node_modules
// Tap level: the REAL TS tap (bundled too) with the REAL compactScreenshot, behind a fake driver socket.
writeFileSync(
  tapEntry,
  `import { createServer, connect } from "node:net";
import { join } from "node:path";
import { Effect } from "effect";
import { CuaDriverActionTap } from ${JSON.stringify(join(root, "src/main/cua-driver-action-tap.ts"))};
import { compactScreenshot } from ${JSON.stringify(join(root, "src/main/agent-image-fit.ts"))};
const quiet = { debug() {}, info() {}, warn() {}, error() {} };
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
export async function throughTap(dir: string, answerLine: string) {
  const up = join(dir, "up.sock"), tapPath = join(dir, "tap.sock");
  let driver: any = null;
  const server = createServer((s) => { driver = s; s.on("data", () => {}); s.on("error", () => {}); });
  await new Promise<void>((r) => server.listen(up, r));
  const tap = new CuaDriverActionTap(() => 1000, quiet as any, compactScreenshot, false);
  await Effect.runPromise(tap.listen({ upstream: up, tap: tapPath }));
  const chunks: Buffer[] = [];
  const client = connect(tapPath);
  client.on("data", (c) => chunks.push(c));
  await new Promise<void>((r) => client.once("connect", () => r()));
  await sleep(80);
  client.write('{"method":"call","name":"screenshot","args":{"pid":1}}\\n');
  await sleep(100);
  driver.write(answerLine);
  await sleep(400);
  client.destroy(); server.close();
  return Buffer.concat(chunks).toString("utf8");
}
`,
);
const tapBuilt = spawnSync("bun", ["build", tapEntry, "--target=node", "--format=cjs", "--external", "electron", "--outfile", join(work, "tap.cjs")], { cwd: root, encoding: "utf8" });
rmSync(tapEntry, { force: true });
if (tapBuilt.status !== 0) throw new Error(tapBuilt.stderr);

const files = Object.fromEntries(Object.keys(cases).map((name) => [name, name.startsWith("not-") ? `${name}.bin` : `${name}.png`]));
// ELECTRON_BIN: a complete copy of Electron.app/Contents/MacOS/Electron, for when the node_modules copy has lost its framework symlinks.
const electron = process.env.ELECTRON_BIN ?? join(root, "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron");
const ran = spawnSync(electron, [join(work, "main.cjs")], { encoding: "utf8", env: { ...process.env, CASES: JSON.stringify(files), ELECTRON_ENABLE_LOGGING: "0" }, timeout: 60000 });
const line = ran.stdout.split("\n").find((l) => l.startsWith("RESULT"));
if (!line) throw new Error(`no result: ${ran.stdout}\n${ran.stderr}`);
const result = JSON.parse(line.slice(6));
const { __tap: tap, ...cases2 } = result;
const golden = { recordedWith: "Electron nativeImage via real compactScreenshot (src/main/agent-image-fit.ts)", quality: 85, files, cases: cases2, tap };
writeFileSync(join(here, "golden-compact.json"), `${JSON.stringify(golden, null, 1)}\n`);
console.log(JSON.stringify(Object.fromEntries(Object.entries(golden.tap).map(([k, v]) => [k, { ...v, line: v.line.slice(0, 120) }])), null, 1));
