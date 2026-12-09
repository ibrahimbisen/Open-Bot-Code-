// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records tests/fixtures/service.json from the REAL TypeScript service parts: orchestrator profiles and memories,
// finalPost, isQuietAnswer, roleName, refusal, tooLarge, and the status posts file (load and save). Then it runs
// record-service-loop.ts, which records tests/fixtures/service-loop.json (the whole service, for the Rust loop).
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/messaging/tools/record-service.ts
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { redactPostText } from "@codebot/logging";
import { Effect } from "effect";
import {
  discordOrchestratorMemories,
  discordOrchestratorProfile,
} from "../../../src/backend/messaging/discord/discord-orchestrator";
import {
  finalPost,
  isQuietAnswer,
  refusal,
  roleName,
  tooLarge,
} from "../../../src/backend/messaging/messaging-service";
import { MessagingStatusPosts } from "../../../src/backend/messaging/messaging-status-posts";
import {
  DiscordApiError,
  MessagingAdapterError,
  TelegramCallError,
  WhatsAppRefusedError,
} from "../../../src/backend/messaging/messaging-types";
import {
  slackOrchestratorMemories,
  slackOrchestratorProfile,
} from "../../../src/backend/messaging/slack/slack-orchestrator";
import { SlackApiError } from "../../../src/backend/messaging/slack/slack-web-api";
import {
  telegramOrchestratorMemories,
  telegramOrchestratorProfile,
} from "../../../src/backend/messaging/telegram/telegram-orchestrator";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const orchestrators = {
  slack: { profile: slackOrchestratorProfile(), memories: slackOrchestratorMemories() },
  discord: { profile: discordOrchestratorProfile(), memories: discordOrchestratorMemories() },
  telegram: { profile: telegramOrchestratorProfile(), memories: telegramOrchestratorMemories() },
};

const answers = [
  null,
  "",
  "Here is the result.\n\n- one\n- two",
  "NO_REPLY",
  "  `NO_REPLY`.  ",
  "**NO_REPLY**",
  '"NO_REPLY\'"',
  "NO_REPLY please",
  "Status: done. All good.",
  "**Status:** partial — two files left",
  "_Status_: blocked by access",
  "status done",
  "Statusdone",
  "  Status: DONE\nmore",
  "The status: done is not first",
  "token xoxb-1234567890-abcdefghij in the text",
];
const finals: unknown[] = [];
for (const type of ["finished", "cancelled"] as const)
  for (const status of ["completed", "failed", "interrupted"] as const)
    for (const answer of type === "cancelled" ? [null] : status === "completed" ? answers : [null, answers[2] ?? null])
      for (const followUp of [false, true])
        for (const teammateRequest of [false, true])
          for (const reason of type === "finished" && status === "failed" ? [null, "The provider refused."] : [null])
            for (const files of [[], [{ name: "a.txt", path: "/tmp/a.txt", mimeType: "text/plain" }]])
              for (const awaitsTeammate of [false, true])
                for (const quiet of [false, true])
                  for (const answerOnly of [false, true])
                    for (const sendsFiles of [false, true]) {
                      if (
                        type === "cancelled" &&
                        (status !== "completed" || files.length || followUp || teammateRequest)
                      )
                        continue;
                      const activity =
                        type === "cancelled"
                          ? { type, link: {}, origin: {} }
                          : {
                              type,
                              link: {},
                              turnId: null,
                              status,
                              origin: null,
                              followUp,
                              teammateRequest,
                              answer,
                              files,
                              reason,
                            };
                      finals.push({
                        input: {
                          type,
                          status,
                          answer,
                          followUp,
                          teammateRequest,
                          reason,
                          files: files.length,
                          awaitsTeammate,
                          quiet,
                          answerOnly,
                          sendsFiles,
                        },
                        output: finalPost(activity as never, awaitsTeammate, quiet, answerOnly, sendsFiles),
                      });
                    }

const quietAnswers = [
  ...answers.filter((a): a is string => a !== null),
  "no_reply",
  "NO_REPLY\n",
  "``NO_REPLY``",
  "'NO_REPLY'.",
  "*_NO_REPLY_*",
];
const quiet = quietAnswers.map((answer) => ({ answer, quiet: isQuietAnswer(answer) }));

const roleNames = [
  "Mods",
  "",
  "a".repeat(100),
  "a".repeat(101),
  `${"a".repeat(99)}😀`,
  `${"a".repeat(98)}😀b`,
  "é".repeat(150),
];
const roles = roleNames.map((name) => ({ name, out: roleName(name) }));

const causes: Array<[string, unknown]> = [
  ["telegram relay down", new TelegramCallError(503, "relay_unavailable", null)],
  ["telegram relay timeout", new TelegramCallError(504, "timeout", null)],
  ["telegram other 503", new TelegramCallError(503, "other", null)],
  ["telegram 400", new TelegramCallError(400, "Bad Request: chat not found", null)],
  ["discord unknown guild", new DiscordApiError("createMessage", "unknown_guild")],
  ["discord other", new DiscordApiError("createMessage", "missing_access", 1000)],
  ["slack", new SlackApiError("chat.postMessage", "channel_not_found")],
  ["whatsapp refused", new WhatsAppRefusedError("463")],
  ["whatsapp place", new Error("place_not_allowed")],
  ["whatsapp read only", new Error("place_read_only")],
  ["whatsapp no account", new Error("no_account")],
  ["whatsapp not connected", new Error("not_connected")],
  ["whatsapp not linked", new Error("not_linked")],
  ["whatsapp not confirmed", new Error("not_confirmed")],
  ["plain error", new Error("something")],
  ["not an error", "text"],
];
const refusals = causes.map(([name, cause]) => ({ name, text: refusal(new MessagingAdapterError({ cause })) }));

const sized: Array<[string, unknown]> = [
  ["code too_large", Object.assign(new Error("x"), { code: "too_large" })],
  ["message file_too_large", new Error("file_too_large")],
  ["ends file is too big", new Error("Telegram: file is too big")],
  ["other", new Error("too big")],
  ["not an error", { code: "too_large" }],
];
const tooLargeCases = sized.map(([name, cause]) => ({ name, tooLarge: tooLarge(cause) }));

// Status posts: load (filtered by connection), change, save.
const post = (connectionId: string, extra: Record<string, unknown> = {}) => ({
  connectionId,
  target: { platformChannelId: "C1", replyThreadId: null },
  messageId: "m1",
  stopToken: null,
  ...extra,
});
const files: Array<{ name: string; text: string | null }> = [
  {
    name: "valid",
    text: JSON.stringify({
      version: 1,
      posts: {
        "link-1:100": post("c1", { stopToken: "s1", extra: "ignored" }),
        "link-2:200": post("c2"),
        "link-3:300": post("c1", { messageId: null, final: { answer: true, text: "done", reaction: "done" } }),
        "link-4:400": post("c1", { final: { answer: false, text: "", reaction: null, replacesAnswer: true } }),
      },
      stops: {
        s1: { linkId: "link-1", authorId: "U1", connectionId: "c1" },
        s2: { linkId: "link-2", authorId: "U2", connectionId: "c2" },
      },
    }),
  },
  { name: "missing file", text: null },
  { name: "not json", text: "{" },
  { name: "version 2", text: JSON.stringify({ version: 2, posts: {}, stops: {} }) },
  {
    name: "bad reaction",
    text: JSON.stringify({
      version: 1,
      posts: { "a:1": post("c1", { final: { answer: true, text: "", reaction: "received" } }) },
      stops: {},
    }),
  },
  {
    name: "missing messageId",
    text: JSON.stringify({
      version: 1,
      posts: {
        "a:1": { connectionId: "c1", target: { platformChannelId: "C", replyThreadId: null }, stopToken: null },
      },
      stops: {},
    }),
  },
  { name: "posts not an object", text: JSON.stringify({ version: 1, posts: [], stops: {} }) },
];
const statusPosts: unknown[] = [];
const dir = mkdtempSync(join(tmpdir(), "codebot-status-posts-"));
try {
  for (const file of files) {
    const path = join(dir, `${file.name.replace(/ /g, "-")}.json`);
    if (file.text !== null) writeFileSync(path, file.text);
    const store = new MessagingStatusPosts(path);
    store.load(new Set(["c1"]));
    const loaded = {
      posts: Object.fromEntries(store.posts),
      stops: Object.fromEntries(store.stops),
      restored: [...store.restored],
    };
    // the service's usual changes: a new post, a final, a removal, a stop token
    store.posts.set("link-9:900", post("c1", { stopToken: "s9" }));
    store.stops.set("s9", { linkId: "link-9", authorId: "U9", connectionId: "c1" });
    if (store.posts.has("link-1:100")) store.posts.delete("link-1:100");
    if (store.posts.has("link-3:300")) store.posts.set("link-3:300", post("c1", { messageId: "m3" }));
    await Effect.runPromise(store.save());
    statusPosts.push({ name: file.name, input: file.text, loaded, saved: readFileSync(path, "utf8") });
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}

const redactions = Object.fromEntries(
  answers.filter((a): a is string => a !== null).map((answer) => [answer, redactPostText(answer)]),
);

writeFileSync(
  join(out, "service.json"),
  `${JSON.stringify({ orchestrators, finals, quiet, roles, refusals, tooLarge: tooLargeCases, statusPosts, redactions })}\n`,
);
console.log(`finals ${finals.length}, statusPosts ${statusPosts.length}`);

await import("./record-service-loop.ts");
