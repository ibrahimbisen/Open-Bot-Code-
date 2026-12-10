// biome-ignore-all lint: fixture recorder, run by hand.
// Records `Buffer.from(text, "base64")` of the Electron app's own Node (the child decodes the `bytes` of a marketplace
// answer with it) for texts with padding, both alphabets, white space, other ASCII, Latin-1 and other UTF-16 units.
// Electron's Node reads a two-byte string's units by their low byte (standalone Node 24 does not: run it in Electron):
//   ELECTRON_RUN_AS_NODE=1 node_modules/electron/dist/Electron.app/Contents/MacOS/Electron \
//     crates/local-server/tools/record-base64.cjs > crates/local-server/tests/fixtures/base64.json
// tests/base64.rs replays it against `codebot_local_server::marketplace::node_base64_decode`.
const pieces = [
  ..."ABCXYZabcxyz0189+/-_",
  "=",
  "==",
  " ",
  "\n",
  "\r\n",
  "\t",
  "!",
  ".",
  "*",
  "\u0000",
  "é",
  "ÿ",
  "Ā",
  "Ł",
  "š",
  "Ľ",
  "İ",
  " ",
  "中",
  "😀",
];
let seed = 7;
const next = (limit) => {
  seed = (seed * 1103515245 + 12345) % 2147483648;
  return seed % limit;
};
const cases = [
  "",
  "a",
  "aGk=",
  "aGk",
  "aGVsbG8gd29ybGQ=",
  "aGVs bG8\n",
  "-_-_",
  "+/+/",
  "YQ==YQ==",
  "YQ=",
  "YQ",
  "Y",
  "aG=k",
  "=aGk",
  "a=Gk",
  "YWJjZA===",
  "!!!!",
  "QUJDREVG\r\n",
  "aŁGk",
  "aĀbšc",
  "aGkĽk",
  "YWJjZ",
  Buffer.from("The quick brown fox jumps over the lazy dog").toString("base64"),
  Buffer.from([0, 255, 128, 64, 1, 2, 3]).toString("base64"),
];
for (let index = 0; index < 400; index += 1) {
  let text = "";
  const length = next(24);
  for (let piece = 0; piece < length; piece += 1) text += pieces[next(pieces.length)];
  cases.push(text);
}
process.stdout.write(
  `${JSON.stringify({ node: process.versions.node, electron: process.versions.electron ?? null, cases: cases.map((text) => [text, Buffer.from(text, "base64").toString("hex")]) })}\n`,
);
