// Writes crates/team/data/emoji-pattern.txt: the source of `emoji-regex` (version of node_modules) with every UTF-16
// surrogate escape moved to a private-use character (U+F0000 + unit - 0xD800), so that the Rust `regex` crate can run it
// over the UTF-16 code units of a text (the Rust side maps the text the same way). Run: node gen-emoji.cjs <path to emoji-regex/index.js>
const fs = require("node:fs");
const path = require("node:path");
const source = require(process.argv[2])().source;
const out = source.replace(/\\u(D[89A-F][0-9A-F]{2})/g, (_, unit) => `\\x{${(0xf0000 + parseInt(unit, 16) - 0xd800).toString(16).toUpperCase()}}`);
if (/\\uD[89A-F]/i.test(out)) throw new Error("surrogate escape left");
fs.writeFileSync(path.join(__dirname, "..", "..", "data", "emoji-pattern.txt"), out);
console.log("pattern length", out.length);
