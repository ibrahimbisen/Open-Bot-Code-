// biome-ignore-all lint: fixture recorder script, run by hand with bun.
// Writes tests/fixtures/app_events.json from the REAL TypeScript `whatsAppInbound` (whatsapp-events.ts) and
// `WhatsAppChatState` (whatsapp-chats.ts): a sequence of received messages, each with the event it gave and what it
// changed in the chat state (the recent messages of the chats and the key facts that changed; all names and
// remembered media). The messages go through the transport's journal form first (the protobuf of the
// `WebMessageInfo` and the alt JIDs), as the app reads them; `tests/app_events.rs` replays them in Rust. No network.
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/whatsapp/tools/record-events.ts
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { sourceText } from "@codebot/i18n/source";
import { proto, type WAMessage } from "@codebot/whatsapp/baileys";
import { WhatsAppChatState } from "../../../src/backend/messaging/whatsapp/whatsapp-chats";
import { whatsAppInbound } from "../../../src/backend/messaging/whatsapp/whatsapp-events";
import type { WhatsAppSenderRules } from "../../../src/backend/messaging/whatsapp/whatsapp-senders";

const NOW = 1_765_000_000_000;
const SENT = NOW / 1000 - 60;
const ME = { number: "15550001111", lid: "999888777666555@lid" };
const ME_JID = "15550001111@s.whatsapp.net";
const BOB = "4915112345678";
const BOB_JID = `${BOB}@s.whatsapp.net`;
const BOB_LID = "777000111@lid";
const QUIET = "4915199999999";
const QUIET_JID = `${QUIET}@s.whatsapp.net`;
const EVE = "4917000000000";
const EVE_JID = `${EVE}@s.whatsapp.net`;
const GROUP = "120363000000000001@g.us";
const OTHER_GROUP = "120363000000000002@g.us";
const OWN_LID_CHAT = "999888777666555@lid";

interface RulesJson {
  ownNumber: boolean;
  contacts: Array<[string, string]>;
  groups: string[];
  readOnly: string[];
}

const DEDICATED: RulesJson = {
  ownNumber: false,
  contacts: [
    [BOB, "Bob"],
    [QUIET, ""],
  ],
  groups: [GROUP],
  readOnly: [],
};
const OWN: RulesJson = { ...DEDICATED, ownNumber: true };
const READ_ONLY: RulesJson = { ...DEDICATED, readOnly: [GROUP, QUIET] };

const setup = {
  me: ME,
  now: NOW,
  ownPosts: ["POST1", "MENU1"],
  threads: { POST1: "T1" },
  lids: { [BOB_LID]: BOB, [OWN_LID_CHAT]: ME.number },
  menus: [
    {
      messageId: "MENU1",
      chatJid: BOB_JID,
      threadKey: "dm",
      buttons: [
        { action: "accept", label: "Approve", token: "tok-a" },
        { action: "decline", label: "Deny", token: "tok-d" },
        { action: "stop", label: "Stop", token: "tok-s" },
      ],
    },
  ],
  chats: [BOB_JID, QUIET_JID, EVE_JID, ME_JID, GROUP, OTHER_GROUP],
  names: [BOB, QUIET, EVE, ME.number],
  files: ["M8", "M9", "M10", "M11", "M12", "M12b", "M13", "X1", "M15", "M30", "M32"].map((id) => `${BOB_JID}|${id}`),
};

interface Case {
  name: string;
  message: WAMessage;
  rules?: RulesJson;
  historyOnly?: boolean;
}

const text = (id: string, remoteJid: string, body: string, extra: Partial<WAMessage> = {}): WAMessage => ({
  key: { remoteJid, fromMe: false, id },
  message: { conversation: body },
  messageTimestamp: SENT,
  pushName: "Bob B.",
  ...extra,
});

const cases: Case[] = [
  { name: "text from an allowed contact", message: text("M1", BOB_JID, "  hello  ") },
  {
    name: "a LID chat with the number as the alt JID",
    message: {
      key: { remoteJid: BOB_LID, remoteJidAlt: BOB_JID, fromMe: false, id: "M2" },
      message: { extendedTextMessage: { text: "via lid" } },
      messageTimestamp: SENT,
      pushName: "Bob",
    },
  },
  {
    name: "a LID chat resolved by the LID mapping",
    message: { key: { remoteJid: BOB_LID, fromMe: false, id: "M3" }, message: { conversation: "mapped" }, messageTimestamp: SENT },
  },
  { name: "an unknown sender on a dedicated number", message: text("M4", EVE_JID, "hi there", { pushName: "  Eve  " }) },
  { name: "an unknown sender, history only", message: text("M5", EVE_JID, "again"), historyOnly: true },
  { name: "an unknown sender without a name", message: text("M5b", EVE_JID, "who", { pushName: "   " }) },
  { name: "an unknown sender on the own number", message: text("M5c", EVE_JID, "hey"), rules: OWN },
  { name: "an approval word answers the latest menu", message: text("M6", BOB_JID, " Yes ") },
  {
    name: "a decline quoting the menu",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M7" },
      message: {
        extendedTextMessage: {
          text: "2",
          contextInfo: { stanzaId: "MENU1", participant: ME_JID, quotedMessage: { conversation: "the menu" } },
        },
      },
      messageTimestamp: SENT,
    },
  },
  {
    name: "an approval word with a file is a message",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M8" },
      message: { imageMessage: { caption: "yes", mimetype: "image/jpeg", fileLength: 10 } },
      messageTimestamp: SENT,
    },
  },
  {
    name: "an image with a caption",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M9" },
      message: { imageMessage: { caption: " look ", mimetype: "image/png", fileLength: 2048 } },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a document",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M10" },
      message: { documentMessage: { fileName: " report.pdf ", mimetype: "application/pdf", fileLength: 99 } },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a voice note",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M11" },
      message: { audioMessage: { ptt: true, mimetype: "audio/ogg; codecs=opus", fileLength: 5 } },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a video with an odd type",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M12" },
      message: { videoMessage: { mimetype: "video/x-weird type" } },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a document without a name",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M12b" },
      message: { documentMessage: {} },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a quote of the contact's image",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M13" },
      message: {
        extendedTextMessage: {
          text: "what about this",
          contextInfo: {
            stanzaId: "M9",
            participant: BOB_JID,
            quotedMessage: { imageMessage: { caption: "look", mimetype: "image/png" } },
          },
        },
      },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a quote of an unknown video",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M13b" },
      message: {
        extendedTextMessage: {
          text: "and this",
          contextInfo: { stanzaId: "X1", participant: QUIET_JID, quotedMessage: { videoMessage: { caption: "clip" } } },
        },
      },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a group message that names me",
    message: {
      key: { remoteJid: GROUP, participant: BOB_JID, fromMe: false, id: "M14" },
      message: {
        extendedTextMessage: {
          text: "@15550001111  please check @4915199999999",
          contextInfo: { mentionedJid: [ME_JID, QUIET_JID] },
        },
      },
      messageTimestamp: SENT,
      pushName: "Bob",
    },
  },
  {
    name: "a group message that names my LID",
    message: {
      key: { remoteJid: GROUP, participant: BOB_JID, fromMe: false, id: "M14b" },
      message: {
        extendedTextMessage: { text: "@999888777666555 hi", contextInfo: { mentionedJid: [OWN_LID_CHAT] } },
      },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a group message for others",
    message: { key: { remoteJid: GROUP, participant: BOB_JID, fromMe: false, id: "M15" }, message: { conversation: "just chatting" }, messageTimestamp: SENT },
  },
  {
    name: "a group reply to a post of this connection",
    message: {
      key: { remoteJid: GROUP, participant: BOB_JID, fromMe: false, id: "M16" },
      message: {
        extendedTextMessage: {
          text: "thanks",
          contextInfo: { stanzaId: "POST1", participant: ME_JID, quotedMessage: { conversation: "the answer" } },
        },
      },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a group reply to someone else",
    message: {
      key: { remoteJid: GROUP, participant: BOB_JID, fromMe: false, id: "M16b" },
      message: {
        extendedTextMessage: {
          text: "@15550001111 see above",
          contextInfo: {
            stanzaId: "M15",
            participant: QUIET_JID,
            quotedMessage: { conversation: "just chatting" },
            mentionedJid: [ME_JID],
          },
        },
      },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a group member by LID with the number as the alt JID",
    message: {
      key: { remoteJid: GROUP, participant: BOB_LID, participantAlt: BOB_JID, fromMe: false, id: "M16c" },
      message: { extendedTextMessage: { text: "@15550001111 lid", contextInfo: { mentionedJid: [ME_JID] } } },
      messageTimestamp: SENT,
    },
  },
  { name: "a group that is not allowed", message: { key: { remoteJid: OTHER_GROUP, participant: BOB_JID, fromMe: false, id: "M17" }, message: { conversation: "@15550001111 hi" }, messageTimestamp: SENT } },
  { name: "a read-only group is kept as history", message: { key: { remoteJid: GROUP, participant: BOB_JID, fromMe: false, id: "M17b" }, message: { extendedTextMessage: { text: "@15550001111 ro", contextInfo: { mentionedJid: [ME_JID] } } }, messageTimestamp: SENT }, rules: READ_ONLY },
  { name: "a read-only contact is kept as history", message: text("M17c", QUIET_JID, "quiet"), rules: READ_ONLY },
  {
    name: "an edit of a remembered message",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M18" },
      message: { protocolMessage: { type: 14, key: { id: "M1" }, editedMessage: { conversation: " hello again " } } },
      messageTimestamp: SENT,
    },
  },
  {
    name: "an edit by someone else changes nothing",
    message: {
      key: { remoteJid: GROUP, participant: QUIET_JID, fromMe: false, id: "M18b" },
      message: { protocolMessage: { type: 14, key: { id: "M15" }, editedMessage: { conversation: "hijack" } } },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a delete",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M19" },
      message: { protocolMessage: { type: 0, key: { id: "M2" } } },
      messageTimestamp: SENT,
    },
  },
  {
    name: "another protocol message is ignored",
    message: { key: { remoteJid: BOB_JID, fromMe: false, id: "M19b" }, message: { protocolMessage: { type: 3 } }, messageTimestamp: SENT },
  },
  {
    name: "a reaction is ignored",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M20" },
      message: { reactionMessage: { key: { id: "M1" }, text: "👍" } },
      messageTimestamp: SENT,
    },
  },
  { name: "a message older than a day", message: text("M21", BOB_JID, "old", { messageTimestamp: NOW / 1000 - 25 * 3600 }) },
  { name: "a status post", message: text("M22", "status@broadcast", "status") },
  { name: "a broadcast list", message: text("M22b", "1234@broadcast", "list") },
  { name: "a ciphertext stub", message: text("M23", BOB_JID, "stub", { messageStubType: 2 }) },
  { name: "an echo of an own post", message: text("POST1", BOB_JID, "echo", { key: { remoteJid: BOB_JID, fromMe: true, id: "POST1" } }) },
  {
    name: "a contact card",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M25" },
      message: {
        contactMessage: {
          displayName: "",
          vcard: "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Smith;Ann;;;\r\nitem1.TEL;type=CELL:tel:+1 555 0100\r\nTEL:+1 555\r\n 0101\r\nEND:VCARD",
        },
      },
      messageTimestamp: SENT,
    },
  },
  {
    name: "several contact cards",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M26" },
      message: {
        contactsArrayMessage: {
          contacts: [
            { displayName: "Ann\\nSmith", vcard: "BEGIN:VCARD\nFN:Ann\nEND:VCARD" },
            { vcard: "BEGIN:VCARD\nFN:Cem\\, Jr.\nTEL:+90 555\nEND:VCARD" },
            { vcard: "" },
          ],
        },
      },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a note in the own chat",
    message: text("M27", ME_JID, "note to self", { key: { remoteJid: ME_JID, fromMe: true, id: "M27" } }),
    rules: OWN,
  },
  {
    name: "the own chat by LID",
    message: text("M27b", OWN_LID_CHAT, "lid note", { key: { remoteJid: OWN_LID_CHAT, fromMe: true, id: "M27b" } }),
    rules: OWN,
  },
  {
    name: "another CodeBot's post in the own chat",
    message: text("M28", ME_JID, sourceText("status.messaging.queued"), { key: { remoteJid: ME_JID, fromMe: true, id: "M28" } }),
    rules: OWN,
  },
  {
    name: "the owner's own post in a contact chat is history",
    message: text("M29", BOB_JID, "sent from the phone", { key: { remoteJid: BOB_JID, fromMe: true, id: "M29" } }),
    rules: OWN,
  },
  {
    name: "the owner's post in an unknown chat is ignored",
    message: text("M29b", EVE_JID, "private", { key: { remoteJid: EVE_JID, fromMe: true, id: "M29b" } }),
    rules: OWN,
  },
  {
    name: "the HD copy of an image is dropped",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M30" },
      message: {
        imageMessage: { mimetype: "image/jpeg" },
        messageContextInfo: { messageAssociation: { associationType: 1, parentMessageKey: { id: "M9" } } },
      },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a disappearing message",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M31" },
      message: { ephemeralMessage: { message: { extendedTextMessage: { text: "disappearing" } } } },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a view-once image",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M32" },
      message: { viewOnceMessageV2: { message: { imageMessage: { mimetype: "image/webp", caption: "once" } } } },
      messageTimestamp: SENT,
    },
  },
  {
    name: "a quote of a post of this connection is no quote",
    message: {
      key: { remoteJid: BOB_JID, fromMe: false, id: "M33" },
      message: {
        extendedTextMessage: {
          text: "about your answer",
          contextInfo: { stanzaId: "POST1", participant: ME_JID, quotedMessage: { conversation: "the answer" } },
        },
      },
      messageTimestamp: SENT,
    },
  },
  { name: "the same message again is remembered once", message: text("M1", BOB_JID, "hello") },
];

function journal(message: WAMessage): string {
  return JSON.stringify({
    message: Buffer.from(proto.WebMessageInfo.encode(message).finish()).toString("base64"),
    ...(message.key.remoteJidAlt ? { remoteJidAlt: message.key.remoteJidAlt } : {}),
    ...(message.key.participantAlt ? { participantAlt: message.key.participantAlt } : {}),
  });
}

/** `decodeJournal` of whatsapp-transport.ts: what the transport reads. */
function decoded(payload: string): WAMessage {
  const { message, remoteJidAlt, participantAlt } = JSON.parse(payload);
  const value = proto.WebMessageInfo.decode(Buffer.from(message, "base64"));
  const key = {
    ...value.key,
    ...(typeof remoteJidAlt === "string" ? { remoteJidAlt } : {}),
    ...(typeof participantAlt === "string" ? { participantAlt } : {}),
  };
  return Object.assign(value, { key }) as WAMessage;
}

function rulesOf(json: RulesJson): WhatsAppSenderRules {
  return {
    ownNumber: json.ownNumber,
    contacts: new Map(json.contacts),
    groups: new Set(json.groups),
    readOnly: new Set(json.readOnly),
  };
}

const chats = new WhatsAppChatState();
for (const menu of setup.menus)
  chats.rememberMenu(menu.messageId, { chatJid: menu.chatJid, threadKey: menu.threadKey, buttons: menu.buttons as never });
const ownPosts = new Set(setup.ownPosts);
const threads = new Map(Object.entries(setup.threads));
const lids = new Map(Object.entries(setup.lids));
const seenIds: string[] = [];
const recorded = [];
const before = { recent: new Map<string, string>(), keys: new Map<string, string>() };
/** The entries of `now` that differ from the last recording. */
function changed<T>(now: Array<[string, T]>, last: Map<string, string>): Record<string, T> {
  const out: Record<string, T> = {};
  for (const [name, value] of now) {
    const text = JSON.stringify(value);
    if (last.get(name) === text) continue;
    last.set(name, text);
    out[name] = JSON.parse(text);
  }
  return out;
}
for (const item of cases) {
  const payload = journal(item.message);
  const event = await whatsAppInbound(decoded(payload), {
    me: setup.me,
    openedAt: NOW - 3_600_000,
    now: NOW,
    rules: rulesOf(item.rules ?? DEDICATED),
    chats,
    isOwnPost: (id) => ownPosts.has(id),
    threadOf: (id) => threads.get(id) ?? null,
    numberForLid: async (lid) => lids.get(lid) ?? null,
    ...(item.historyOnly ? { historyOnly: true } : {}),
  });
  const id = item.message.key.id as string;
  if (!seenIds.includes(id)) seenIds.push(id);
  recorded.push({
    name: item.name,
    journal: payload,
    rules: item.rules ?? DEDICATED,
    historyOnly: item.historyOnly === true,
    event: JSON.parse(JSON.stringify(event)),
    state: JSON.parse(
      JSON.stringify({
        recent: changed(
          setup.chats.map((chat) => [chat, chats.recent(chat, null, 500)]),
          before.recent,
        ),
        keys: changed(
          seenIds.map((seen) => [seen, chats.keyOf(seen)]),
          before.keys,
        ),
        names: Object.fromEntries(setup.names.map((user) => [user, chats.name(user)])),
        media: setup.files.filter((fileId) => chats.media(fileId) !== null),
      }),
    ),
  });
}

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures", "app_events.json");
// One line per case: the file stays small and a change shows as the cases it touches.
const lines = recorded.map((item) => JSON.stringify(item));
writeFileSync(out, `{"setup":${JSON.stringify(setup)},\n"cases":[\n${lines.join(",\n")}\n]}\n`);
console.log(`wrote ${recorded.length} cases to ${out}`);
