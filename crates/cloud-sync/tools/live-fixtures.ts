// Writes the live page fixtures that the Rust tests compare with (crates/cloud-sync/tests/fixtures/):
// the doc excerpts of live-doc-excerpt.ts and the preview pages of live-page-preview-page.ts.
// Run from the repository: node_modules/.bin/tsx crates/cloud-sync/tools/live-fixtures.ts
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { liveDocExcerpt } from "../../../src/main/live-pages/live-doc-excerpt";
import { livePagePreviewHtml } from "../../../src/main/live-pages/live-page-preview-page";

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
