// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/events.json from the REAL TypeScript event readers: Slack events and button clicks,
// Discord deliveries and button clicks, Telegram updates (with the chat state they change).
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/messaging/tools/record-events.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { discordInboundAction, discordInboundMessage } from "../../../src/backend/messaging/discord/discord-events";
import { slackInboundAction, slackInboundMessage } from "../../../src/backend/messaging/slack/slack-events";
import { TelegramChatState } from "../../../src/backend/messaging/telegram/telegram-chats";
import {
  parseTelegramUpdate,
  telegramLink,
  telegramPlacement,
  telegramRemoval,
  telegramThreadKey,
  telegramUpdateEvent,
} from "../../../src/backend/messaging/telegram/telegram-updates";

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
type R = () => number;
const pick = <T>(r: R, list: T[]): T => list[Math.floor(r() * list.length)] as T;
const chance = (r: R, p: number) => r() < p;
const clean = (value: unknown) => (value === undefined ? undefined : JSON.parse(JSON.stringify(value)));

// ---- Slack ----
const SLACK_TEXTS = [
  "<@UBOT> hello",
  "hello",
  "",
  "<@U1ABC> hi there",
  " <@U1ABC|ann> hi",
  "<@UBOT|bot> and <@U2DEF>",
  "see <https://a.b|x> &amp; <#C1|dev>",
  "<!here> go",
  "plain thread reply",
  "<@UBOT>",
  "  <@UBOT> x",
  "mail <mailto:a@b.c|a@b.c>",
];
function slackEvent(r: R): any {
  const type = pick(r, ["app_mention", "message", "message", "message", "reaction_added"]);
  const event: any = {
    type,
    channel: pick(r, ["C1", "D1", "G1"]),
    ts: pick(r, ["1700000000.000100", "1700000001.000200"]),
    user: pick(r, ["U1ABC", "U2DEF", "UBOT"]),
  };
  if (chance(r, 0.9)) event.text = pick(r, SLACK_TEXTS);
  if (type === "message" && chance(r, 0.4)) event.channel_type = "im";
  if (chance(r, 0.4)) event.thread_ts = pick(r, ["1700000000.000100", "1699999999.000900", ""]);
  if (chance(r, 0.1)) event.bot_id = "B1";
  if (chance(r, 0.1)) event.subtype = pick(r, ["file_share", "message_changed", "bot_message"]);
  if (chance(r, 0.15))
    event.files = [
      { id: "F1", name: "a.txt", mimetype: "text/plain", size: 5, url_private_download: "https://files.slack.com/a" },
      { id: "F2" },
      7,
    ];
  if (chance(r, 0.05)) delete event.channel;
  if (chance(r, 0.05)) event.user = 7;
  return event;
}
const slackMessages = Array.from({ length: 500 }, (_, i) => {
  const r = rng(1000 + i);
  const payload: any = { team_id: chance(r, 0.92) ? "T1" : "T2", event: slackEvent(r) };
  if (chance(r, 0.03)) payload.event = "x";
  return { payload, result: clean(slackInboundMessage(payload, "T1", "UBOT")) ?? null };
});
const slackActions = Array.from({ length: 200 }, (_, i) => {
  const r = rng(2000 + i);
  const payload: any = {
    type: chance(r, 0.9) ? "block_actions" : "view_submission",
    team: chance(r, 0.92) ? { id: "T1" } : { id: "T2" },
    user: chance(r, 0.95) ? { id: "U1ABC" } : {},
    channel: chance(r, 0.95) ? { id: "C1" } : "x",
    message: chance(r, 0.95)
      ? { ts: "1700000000.000100", ...(chance(r, 0.5) ? { thread_ts: "1699999999.000900" } : {}) }
      : {},
    actions: chance(r, 0.95)
      ? [
          {
            action_id: pick(r, ["codebot_accept", "codebot_decline", "codebot_stop", "other"]),
            value: pick(r, ["tok", "", 5, "t:2"]),
          },
          { action_id: "codebot_stop", value: "second" },
        ]
      : [],
  };
  return { payload, result: clean(slackInboundAction(payload, "T1")) ?? null };
});

// ---- Discord ----
const DISCORD_TEXTS = ["<@77> hello", "hi <@!5> <@&9> <#3> <a:wave:1> <:smile:2>", "", "plain", "  <@77>  "];
function attachment(r: R, n: number) {
  return {
    id: String(n),
    filename: `f${n}.png`,
    contentType: pick(r, ["image/png", null]),
    size: Math.floor(r() * 5000),
    url: `https://cdn.discordapp.com/f${n}.png`,
  };
}
function discordMessage(r: R): any {
  const message: any = {
    id: pick(r, ["1000", "1001"]),
    channelId: "55",
    authorId: pick(r, ["5", "6"]),
    authorName: "Ann",
    content: pick(r, DISCORD_TEXTS),
    replyTo: null,
    attachments: chance(r, 0.3) ? [attachment(r, 1), attachment(r, 2)] : [],
    sentAt: "2026-01-01T00:00:00.000Z",
  };
  if (chance(r, 0.5)) message.authorRoleIds = pick(r, [[], ["7"], ["7", "8"]]);
  else if (chance(r, 0.2)) message.authorRoleIds = null;
  if (chance(r, 0.6)) {
    message.replyTo = {
      messageId: "900",
      authorIsBot: chance(r, 0.6),
      rootId: chance(r, 0.5) ? "800" : null,
      quote: chance(r, 0.7)
        ? {
            authorId: "77",
            authorName: "Bot",
            content: pick(r, DISCORD_TEXTS),
            sentAt: "2026-01-01T00:00:00.000Z",
            attachments: chance(r, 0.3) ? [attachment(r, 3)] : [],
            embeds: chance(r, 0.3) ? ["<@5> embed text", "second"] : [],
            forwarded: chance(r, 0.3),
          }
        : null,
    };
  }
  return message;
}
const discordMessages = Array.from({ length: 300 }, (_, i) => {
  const message = discordMessage(rng(3000 + i));
  return { message, result: clean(discordInboundMessage(message)) };
});
const CUSTOM_IDS = [
  "codebot:accept:tok",
  "codebot:decline:tok",
  "codebot:stop:tok",
  "codebot:stop",
  "codebot:stop:a:b",
  "codebot:nope:tok",
  "other:accept:tok",
  "codebot::tok",
  "codebot:accept:",
  "",
];
const discordActions = CUSTOM_IDS.map((customId, i) => {
  const interaction = {
    id: "9",
    channelId: "55",
    messageId: "56",
    replyToId: i % 2 ? "57" : null,
    userId: "5",
    customId,
  };
  return { interaction, result: clean(discordInboundAction(interaction)) ?? null };
});

// ---- Telegram ----
const BOT_ID = "99";
const CHAT_ID = "-100";
const TG_TEXTS = [
  "@mybot hello",
  "hello @MyBot there",
  "\u{1F600} @mybot emoji first",
  "plain talk",
  "",
  "/start abc123",
  "/start@mybot",
  "/start",
  "/help@mybot now",
  "/stop",
  "ask @mybot2 instead",
  "a @mybot b @mybot c",
  "café @mybot",
];
function person(r: R, id: number) {
  return {
    id,
    first_name: pick(r, ["Ann", "Bo", ""]),
    ...(chance(r, 0.5) ? { last_name: "Lee" } : {}),
    ...(chance(r, 0.4) ? { username: "u" + id } : {}),
    ...(chance(r, 0.1) ? { is_bot: true } : {}),
  };
}
function entitiesFor(r: R, text: string): any[] {
  const list: any[] = [];
  for (const handle of ["@mybot", "@MyBot", "@mybot2"]) {
    const at = text.indexOf(handle);
    if (at >= 0 && chance(r, 0.9)) list.push({ type: "mention", offset: at, length: handle.length });
  }
  if (chance(r, 0.15)) list.push({ type: "text_mention", offset: 0, length: 3, user: { id: Number(BOT_ID) } });
  if (text.startsWith("/") && chance(r, 0.8))
    list.push({ type: "bot_command", offset: 0, length: text.split(" ")[0]!.length });
  if (chance(r, 0.05)) list.push({ type: "bold", offset: "x" });
  return list;
}
function fileOf(r: R, n: number) {
  return {
    file_id: "F" + n,
    ...(chance(r, 0.5) ? { file_name: "name" + n } : {}),
    ...(chance(r, 0.5) ? { mime_type: "text/plain" } : {}),
    ...(chance(r, 0.5) ? { file_size: 10 * n } : {}),
  };
}
function telegramMessage(r: R, messageId: number): any {
  const type = pick(r, ["private", "group", "supergroup", "supergroup"]);
  const chat: any = { id: type === "private" ? Number(pick(r, ["42", CHAT_ID])) : Number(CHAT_ID), type };
  if (type !== "private" && chance(r, 0.7)) chat.title = pick(r, ["Team", "  Padded  ", ""]);
  if (type === "supergroup" && chance(r, 0.3)) chat.is_forum = true;
  const text = pick(r, TG_TEXTS);
  const message: any = {
    message_id: messageId,
    date: 1_700_000_000 + messageId,
    chat,
    from: person(r, pick(r, [5, 6, 7])),
  };
  if (chance(r, 0.85)) {
    message.text = text;
    if (chance(r, 0.9)) message.entities = entitiesFor(r, text);
  } else {
    message.caption = text;
    message.caption_entities = entitiesFor(r, text);
    if (chance(r, 0.6)) message.photo = [fileOf(r, 1), fileOf(r, 2)];
    else message.document = fileOf(r, 3);
  }
  if (chance(r, 0.1)) message.video = fileOf(r, 4);
  if (chance(r, 0.05)) message.voice = fileOf(r, 3);
  if (chance(r, 0.3)) {
    message.reply_to_message = {
      message_id: pick(r, [1, 2, 3, messageId - 1]),
      date: 1_699_999_000,
      from: chance(r, 0.4) ? { id: Number(BOT_ID), first_name: "Bot" } : person(r, pick(r, [5, 6])),
      ...(chance(r, 0.7) ? { text: pick(r, ["earlier text", "x"]) } : {}),
      ...(chance(r, 0.2) ? { document: fileOf(r, 5) } : {}),
    };
    if (chance(r, 0.15)) delete message.reply_to_message.from;
    if (chance(r, 0.2)) message.quote = { text: "quoted part" };
  }
  if (chance(r, 0.25)) {
    message.message_thread_id = pick(r, [3, 12, 0]);
    if (chance(r, 0.5)) message.is_topic_message = true;
  }
  if (chance(r, 0.04)) message.new_chat_title = pick(r, ["New title", "  "]);
  if (chance(r, 0.03)) message.migrate_to_chat_id = -200;
  if (chance(r, 0.03)) message.left_chat_member = { id: Number(pick(r, [BOT_ID, "5"])) };
  if (chance(r, 0.04)) delete message.from;
  if (chance(r, 0.03)) delete message.message_id;
  return message;
}
function telegramUpdate(r: R, id: number): any {
  const kind = pick(r, [
    "message",
    "message",
    "message",
    "message",
    "message",
    "callback_query",
    "callback_query",
    "my_chat_member",
    "edited_message",
  ]);
  if (kind === "callback_query")
    return {
      update_id: id,
      callback_query: {
        id: chance(r, 0.95) ? "cq" + id : 7,
        from: person(r, 5),
        data: pick(r, ["a:tok", "d:tok2", "s:tok3", "a:", "x:nope", 5]),
        message: chance(r, 0.9)
          ? {
              message_id: pick(r, [3, 4, 9]),
              chat: { id: Number(pick(r, [CHAT_ID, CHAT_ID, "-5"])), type: pick(r, ["private", "supergroup"]) },
              ...(chance(r, 0.3) ? { message_thread_id: 3 } : {}),
            }
          : undefined,
      },
    };
  if (kind === "my_chat_member")
    return {
      update_id: id,
      my_chat_member: {
        new_chat_member: {
          status: pick(r, ["kicked", "left", "member"]),
          user: { id: Number(pick(r, [BOT_ID, "5"])) },
        },
      },
    };
  if (kind === "edited_message") return { update_id: id, edited_message: telegramMessage(r, id) };
  return { update_id: id, message: telegramMessage(r, id) };
}
function probes(state: TelegramChatState) {
  return {
    title: state.title,
    names: Object.fromEntries(["5", "6", "7", "99"].map((id) => [id, state.name(id)])),
    threads: Object.fromEntries(
      Array.from({ length: 40 }, (_, n) => [String(n), state.threadOf(n)]).filter(([, v]) => v !== null),
    ),
    recent: clean(state.recent(null, 50, {})),
  };
}
const telegramRuns = Array.from({ length: 250 }, (_, i) => {
  const r = rng(4000 + i);
  const chatId = pick(r, [CHAT_ID, CHAT_ID, "42"]);
  const state = new TelegramChatState(pick(r, ["Team", ""]), pick(r, ["mybot", "mybot", ""]));
  const start = { title: state.title, botUsername: state.botUsername };
  const updates = Array.from({ length: 1 + Math.floor(r() * 4) }, (_, k) => telegramUpdate(r, 10 * (i + 1) + k));
  const steps = updates.map((update) => ({
    update,
    event: clean(telegramUpdateEvent(update, BOT_ID, chatId, state)) ?? null,
    removal: telegramRemoval(update, BOT_ID, chatId),
    link: clean(telegramLink(update)) ?? null,
  }));
  return { chatId, state: start, steps, after: probes(state) };
});
const placements = [
  { platformChannelId: "1", replyThreadId: "t5:77" },
  { platformChannelId: "1", replyThreadId: "dm:3" },
  { platformChannelId: "1", replyThreadId: "9:12" },
  { platformChannelId: "1", replyThreadId: "9" },
  { platformChannelId: "1", replyThreadId: "t0:4" },
  { platformChannelId: "1", replyThreadId: null },
  { platformChannelId: "1" },
].map((target) => ({
  target,
  placement: clean(telegramPlacement(target as any)),
  threadKey: telegramThreadKey(target as any),
}));
const parse = [
  new TextEncoder().encode('{"update_id":1}'),
  new TextEncoder().encode("[1]"),
  new TextEncoder().encode("nope"),
].map((body) => ({
  body: Array.from(body),
  result: clean(parseTelegramUpdate(body)) ?? null,
}));

writeFileSync(
  join(out, "events.json"),
  JSON.stringify({ slackMessages, slackActions, discordMessages, discordActions, telegramRuns, placements, parse }),
);
const hit = (list: { result: unknown }[]) => list.filter((c) => c.result !== null).length;
console.log(
  `slack messages ${hit(slackMessages)}/${slackMessages.length}, actions ${hit(slackActions)}/${slackActions.length}, discord actions ${hit(discordActions)}/${discordActions.length}`,
);
console.log(
  `telegram events ${telegramRuns.flatMap((r) => r.steps).filter((s) => s.event).length}/${telegramRuns.flatMap((r) => r.steps).length}`,
);
