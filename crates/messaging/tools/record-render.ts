// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/render.json from the REAL TypeScript text functions (chunks, Slack mrkdwn, Telegram HTML,
// mention names, Discord and Slack plain text).
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/messaging/tools/record-render.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  discordContextText,
  discordMentionIds,
  discordPlainText,
} from "../../../src/backend/messaging/discord/discord-events";
import { chunkMarkdown } from "../../../src/backend/messaging/messaging-chunks";
import { withMentionNames } from "../../../src/backend/messaging/messaging-mentions";
import { plainText, slackMentionIds } from "../../../src/backend/messaging/slack/slack-events";
import { slackChunks, slackMrkdwn, slackPingedUsers } from "../../../src/backend/messaging/slack/slack-render";
import {
  escapeHtml,
  hasTelegramMention,
  telegramChunks,
  telegramHtml,
  telegramPlainText,
} from "../../../src/backend/messaging/telegram/telegram-render";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

function rng(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const TOKENS = [
  "**",
  "*",
  "_",
  "__",
  "~~",
  "`",
  "```",
  "```rust",
  "\n",
  "\n",
  "\n- ",
  "\n# ",
  "\n> ",
  "\n  * ",
  "@",
  "@12345",
  "@bob_12345",
  "@U12ABC",
  "<@U12ABC>",
  "<@U12ABC|ann>",
  "<!here>",
  "<#C1|general>",
  "<https://a.b/c|label>",
  "<mailto:a@b.c|a@b.c>",
  "[a](https://x.y/z)",
  "[b](http://q?a=1&b=2)",
  "[c](not a link)",
  "<",
  ">",
  "&",
  "&amp;",
  '"',
  "\u{1F600}",
  "é",
  "\r",
  "  ",
  " ",
  "text",
  "word",
  "a1",
  "123",
  "9",
  "⁠",
  "",
  "",
  "<@123>",
  "<@!456>",
  "<@&789>",
  "<#42>",
  "<:smile:99>",
  "<a:wave:100>",
  " ",
  "﻿",
  " ",
  "x_y_z",
  "snake_case_name",
  "2*3*4",
  "~",
  "`code`",
];

const samples: string[] = [
  "",
  "hello",
  "**bold** and *italic* and _under_ and ~~strike~~",
  "# Heading\n- one\n- two\n> quote\n> more\nplain",
  "```js\nconst a = 1 < 2;\n```\nafter",
  "```\nunterminated fence\nline",
  "[link](https://example.com/a?b=1&c=2) and @12345 and @bob_12345 and `@12345`",
  "<@U12ABC> said <!here> in <#C1|general>: see <https://a.b/c|label> or <mailto:x@y.z>",
  "a ".repeat(2000),
  "line\n".repeat(900),
  `${"word ".repeat(500)}\n\`\`\`\n${"code line\n".repeat(400)}\`\`\``,
  "\u{1F600}".repeat(5000),
  `${"x".repeat(3999)}\u{1F600}${"y".repeat(10)}`,
  "*a**b**c*",
  "**a *b** c*",
  "_a *b_ c*",
  "<b>not html</b> & <i>",
  "1. first\n2. second\n   - nested\n\t- tabbed",
];

const random: string[] = [];
for (let seed = 1; seed <= 600; seed++) {
  const r = rng(seed * 7919);
  const n = 2 + Math.floor(r() * 14);
  let text = "";
  for (let i = 0; i < n; i++) text += TOKENS[Math.floor(r() * TOKENS.length)];
  random.push(text);
}
const inputs = [...samples, ...random];

const names: Record<string, string> = { "12345": "Ana", "123": "Bo <b>", U12ABC: "Ann" };
const mentionName = (id: string) => names[id] ?? id;

const cases = inputs.map((input) => {
  const limits = [40, 120, 3900];
  return {
    input,
    chunks: limits.map((limit) => chunkMarkdown(input, limit)),
    slackMrkdwn: slackMrkdwn(input),
    slackMrkdwnMentions: slackMrkdwn(input, true),
    slackPinged: slackPingedUsers(input),
    slackChunks: slackChunks(input),
    telegramHtml: telegramHtml(input),
    telegramHtmlNames: telegramHtml(input, mentionName),
    telegramChunks: telegramChunks(input),
    telegramPlain: telegramPlainText(input),
    telegramHasMention: hasTelegramMention(input),
    escapeHtml: escapeHtml(input),
    withMentionNames: withMentionNames(input, new Map(Object.entries(names))),
    slackPlain: plainText(input, "U0BOT"),
    slackMentionIds: slackMentionIds(input, "U12ABC"),
    discordPlain: discordPlainText(input),
    discordMentionIds: discordMentionIds(input),
    discordContext: discordContextText(
      discordPlainText(input),
      [{ id: "1", filename: "a.png", contentType: null, size: 1, url: "https://x/y" }],
      [Array.from(input).slice(0, 40).join("")],
      input.length % 2 === 0,
    ),
  };
});

writeFileSync(join(out, "render.json"), JSON.stringify({ names, cases }));
console.log(`wrote render.json (${cases.length} cases)`);
