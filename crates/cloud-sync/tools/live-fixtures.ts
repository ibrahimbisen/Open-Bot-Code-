// Writes the live page fixtures that the Rust tests compare with (crates/cloud-sync/tests/fixtures/):
// the doc excerpts of live-doc-excerpt.ts, the preview pages of live-page-preview-page.ts, the live app files of
// live-app-file.ts and the share inputs of live-page-shares-inputs.ts.
// Run from the repository: node_modules/.bin/tsx crates/cloud-sync/tools/live-fixtures.ts
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  decodeLiveText,
  encodeLiveApp,
  isLiveApp,
  isLiveDoc,
  liveStorageSize,
  mergeLiveStorage,
  parseLiveApp,
  sameLiveStorage,
} from "../../../src/main/live-pages/live-app-file";
import { liveDocExcerpt } from "../../../src/main/live-pages/live-doc-excerpt";
import { livePagePreviewHtml } from "../../../src/main/live-pages/live-page-preview-page";
import {
  parseLivePagePeopleInput,
  parseLivePageShareAddInput,
  parseLivePageShareChangeInput,
  parseLivePageShareRemoveInput,
  parseLivePageSharesInput,
} from "../../../src/main/live-pages/live-page-shares-inputs";

const out = join(import.meta.dirname, "../tests/fixtures");
const emoji = "\u{1F600}";
const excerpts = [
  "",
  "plain text",
  '<html><head><title>T</title></head><BODY class="a>b"><h1>Plan &amp; goals</h1><p>One&nbsp;two   three</p></body></html>',
  "<ul><li>First<li>Second</ul><ol><li>Third</li></ol>",
  "<table><tr><th>a</th><td>b</td></tr><tr><td>c</td></tr></table>",
  "<p>a &#0; &#x1234567; &#1234567; &#x10FFFF; &#x110000; &bogus; &AMP; &Lt; &apoſ; < b</p>",
  "<p>&#x1F600; &#128512;x</p>",
  "<bodyx>a</bodyx>",
  "<body>a<body>b",
  "<BODY\n>c",
  "<bodyſ>d",
  "<style>a{}",
  "<script>x</SCRIPT>after",
  "<sCrIpT>x</script >after</p>",
  "<ſcript>visible</ſcript>",
  "<Key>k</Key>",
  "İ<script>hidden</script>shown",
  "<!-- note --><p>a</p><!-- open",
  "<p title='a>b'>quoted</p><p title=\"x\">y",
  "<h2>Heading <em>with</em> words</h2>text after<h7>no</h7>",
  "<div>one</div><section>two</section><article>three</article><blockquote>four</blockquote><pre>five\n  six</pre>",
  "<br>a<br/>b<hr>c<label>d</label><main>e</main>",
  "<svg><text>gone</text></svg><noscript>gone</noscript><template>gone</template>visible",
  "  ﻿ text 　 here \t\n",
  `<p>${"x".repeat(158)}${emoji}tail</p>`,
  `<p>${"x".repeat(159)}${emoji}</p>`,
  `<p>${"y".repeat(400)}</p>`,
  Array.from({ length: 30 }, (_, index) => `<p>${index}</p>`).join(""),
  Array.from({ length: 20 }, (_, index) => `<li>item ${index}`).join(""),
  `<p>${"z".repeat(250_000)}</p>`,
  "<p>a</p\n><p>b</ p><p>c",
  "<1>not a tag</1><a1b>tag</a1b>",
  "<p>unclosed &amp",
  "<h1>a<li>b</h1>c",
];
writeFileSync(
  join(out, "live-doc-excerpts.json"),
  `${JSON.stringify(excerpts.map((input) => [input, liveDocExcerpt(input)]))}\n`,
);
const storage = new Map([
  ["b", "</script>  <"],
  ["a", "x"],
  ["1", emoji],
]);
const pages = [
  ["<p>x</p>", new Map()],
  ["  <!DOCTYPE html>\n<p>x</p>", storage],
  ["﻿<!doctype html lang=x><p>y</p>", storage],
  ["<!doctypex", new Map()],
  ["<html><!DOCTYPE html>", new Map([["k", "v"]])],
  ["\n\t<!DOCTYPE html", new Map()],
] as const;
writeFileSync(
  join(out, "live-preview-pages.json"),
  `${JSON.stringify(pages.map(([html, values]) => [html, [...values], livePagePreviewHtml(html, values)]))}\n`,
);

// Live app files: parse, encode, merge (user data: each storage entry must survive exactly).
const app = (html: string, entries: [string, string][]) => encodeLiveApp(html, new Map(entries));
const texts = [
  "",
  "<p>page</p>",
  '<p>doc</p><div id="cloudsync-live-state" hidden></div>',
  app("<p>app</p>", []),
  app("<!doctype html><p>app</p>", [
    ["b", "2"],
    ["a", "</script><!--"],
    ["10", "ten"],
    ["9", "nine"],
    ["é", emoji],
    ["nested", '{"x":[1,2,{"y":null}],"z":"w"}'],
  ]),
  `${app("<p>a</p>", [["k", "v"]])}\r\ntrailing html`,
  `${app("<p>a</p>", [["k", "v"]])}\n`,
  app("<p>a</p>", [["k", "v"]]).replace('"v":1', '"v":2'),
  app("<p>a</p>", [["k", "v"]]).replace('"v":1', '"v":"1"'),
  app("<p>a</p>", [["k", "v"]]).replace(',"v":1', ""),
  app("<p>a</p>", [["k", "v"]]).replace(
    '{"storage":{"k":"v"},"v":1}',
    '{"storage":{"k":{"deep":[1,2.50,true]},"n":12e2},"v":1}',
  ),
  app("<p>a</p>", [["k", "v"]]).replace('{"storage":{"k":"v"},"v":1}', '{"storage":[1],"v":1}'),
  app("<p>a</p>", [["k", "v"]]).replace('{"storage":{"k":"v"},"v":1}', "not json"),
  app("<p>a</p>", [["k", "v"]]).replace('{"storage":{"k":"v"},"v":1}', '{"storage":{"k":"v","k":"w"},"v":1}'),
  `${app("<p>one</p>", [["a", "1"]])}${app("<p>two</p>", [["b", "2"]])}`,
];
const merges: [string, string][][] = [
  [
    [
      ["a", "1"],
      ["b", "2"],
    ],
    [
      ["a", "1"],
      ["b", "3"],
    ],
    [
      ["a", "4"],
      ["b", "2"],
    ],
  ],
  [[["a", "1"]], [["a", "2"]], [["a", "3"]]],
  [
    [
      ["a", "1"],
      ["b", "1"],
    ],
    [["b", "1"]],
    [
      ["a", "1"],
      ["b", "2"],
      ["c", "3"],
    ],
  ],
  [
    [["a", "1"]],
    [
      ["a", "1"],
      ["new", "local"],
    ],
    [["new", "remote"]],
  ],
  [[["s", '{"x":1,"y":2,"z":[1]}']], [["s", '{"x":5,"y":2,"z":[1]}']], [["s", '{"x":1,"y":7,"z":[1,2]}']]],
  [[["s", '{"list":[1,2,3]}']], [["s", '{"list":[1,2,3,4]}']], [["s", '{"list":[0,1,2,3]}']]],
  [[["s", '{"a":{"b":1}}']], [["s", '{"a":{"b":1,"c":2}}']], [["s", '{"a":null}']]],
  [[["t", "plain"]], [["t", "plain local"]], [["t", "plain remote"]]],
  [[], [["x", "1"]], [["x", "1"]]],
  [[["d", "1"]], [], [["d", "2"]]],
  [[["n", "1.0"]], [["n", "1"]], [["n", "1.00"]]],
];
const live = {
  files: texts.map((text) => {
    const parsed = parseLiveApp(text);
    return [
      text,
      isLiveApp(text),
      isLiveDoc(text),
      parsed.kind,
      "html" in parsed ? parsed.html : null,
      parsed.kind === "app" ? [...parsed.storage] : null,
      parsed.kind === "app" ? liveStorageSize(parsed.storage) : null,
    ];
  }),
  merges: merges.map(([base, local, remote]) => [
    base,
    local,
    remote,
    [...mergeLiveStorage(new Map(base), new Map(local), new Map(remote))],
    sameLiveStorage(new Map(local), new Map(remote)),
  ]),
  decoded: [
    [0x68, 0x69],
    [0xef, 0xbb, 0xbf, 0x61],
    [0xff, 0xfe, 0x61, 0x00],
    [0xc3, 0xa9, 0xff, 0x41],
    [...Buffer.from('<meta charset="windows-1252"><p>\x93x\x94</p>', "latin1")],
    [...Buffer.from('<meta http-equiv="Content-Type" content="text/html; charset=iso-8859-2"><p>\xb1</p>', "latin1")],
    [...Buffer.from("<p>caf\xe9</p>", "latin1")],
  ].map((bytes) => [bytes, decodeLiveText(Uint8Array.from(bytes))]),
};
writeFileSync(join(out, "live-files.json"), `${JSON.stringify(live)}\n`);

const outcome = (parse: (value: unknown) => unknown, value: unknown) => {
  try {
    return { ok: parse(value) };
  } catch (error) {
    return { error: error instanceof Error ? error.message : String(error) };
  }
};
const paths: unknown[] = [
  "/a.live",
  "/A.LIVE",
  "/dir/a.live",
  "a.live",
  "/a.txt",
  "/../a.live",
  "/./a.live",
  "//a.live",
  "/a\\b.live",
  "/a\u0007.live",
  "/a\u0085.live",
  "/ſ.live",
  "",
  5,
  "/x".repeat(2100) + ".live",
];
const shareValues: unknown[] = [
  null,
  "x",
  [],
  {},
  ...paths.map((path) => ({ path })),
  ...["bo", " bo ", "b", "  b  ", "", 3, "x".repeat(100), "x".repeat(101), "İİ"].map((query) => ({
    path: "/a.live",
    query,
  })),
  ...[
    { target: "user", id: "bob", canEdit: true },
    { target: "group", id: "team", canEdit: false },
    { target: "email", id: "bob", canEdit: true },
    { target: "user", id: "", canEdit: true },
    { target: "user", id: "x".repeat(256), canEdit: true },
    { target: "user", id: "bob", canEdit: "yes" },
    { target: "user", id: "bob" },
  ].map((value) => ({ path: "/a.live", ...value })),
  ...["7", "007", "12345678901234567890", "123456789012345678901", "-1", "1.5", "", 7, "٣"].flatMap((shareId) => [
    { path: "/a.live", shareId, canEdit: true },
    { path: "/a.live", shareId },
  ]),
  { path: "/a.txt", shareId: "x" },
];
const shareParsers = {
  shares: parseLivePageSharesInput,
  people: parseLivePagePeopleInput,
  add: parseLivePageShareAddInput,
  change: parseLivePageShareChangeInput,
  remove: parseLivePageShareRemoveInput,
};
writeFileSync(
  join(out, "live-share-inputs.json"),
  `${JSON.stringify(
    Object.entries(shareParsers).map(([name, parse]) => [
      name,
      shareValues.map((value) => [value, outcome(parse, value)]),
    ]),
  )}\n`,
);
