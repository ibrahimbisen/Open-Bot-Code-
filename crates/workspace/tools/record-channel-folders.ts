// Records the channel folders the TypeScript app gives each agent (`ChannelStore.memberFolders`, which
// `effectiveAgentFolders` and so the explorer scope use).
//   bun crates/workspace/tools/record-channel-folders.ts
// Each case fills `projection_channels` (the real schema of migration 18) with channel JSON in order (the rowid
// order) and stores the folders the real ChannelStore gives each listed agent. crates/workspace/tests/channel_folders.rs
// replays them against `channel_member_folders`.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath } from "node:url";
import { ChannelStore } from "../../../src/backend/channel-store";
import type { CodeBotDatabase } from "../../../src/backend/codebot-database";
import { CHANNEL_SCHEMA_SQL } from "../../../src/backend/migrations/0018-channels";

interface Case {
  name: string;
  /** Channel JSON objects, stored in this order. */
  channels: unknown[];
  /** Agents whose folders are recorded. */
  agents: string[];
}

const member = (agentId: unknown) => ({ agentId, joinedAt: "2026-01-01T00:00:00.000Z" });
const long = "\u{1f600}".repeat(2_048);

const cases: Case[] = [
  {
    name: "members share folders in channel order, first one wins",
    channels: [
      { id: "c1", name: "Design", folders: ["/work/site", "/work/shared"], members: [member("a1"), member("a2")] },
      { id: "c2", name: "Docs", folders: ["/work/shared", "/work/docs"], members: [member("a2"), member("a3")] },
      { id: "c3", name: "Ops", folders: ["/srv"], members: [member("a3")] },
    ],
    agents: ["a1", "a2", "a3", "nobody"],
  },
  {
    name: "archived channels give nothing",
    channels: [
      { id: "c1", folders: ["/old"], members: [member("a1")], archived: true },
      { id: "c2", folders: ["/one"], members: [member("a1")], archived: 1 },
      { id: "c3", folders: ["/kept"], members: [member("a1")], archived: false },
      { id: "c4", folders: ["/text"], members: [member("a1")], archived: "true" },
      { id: "c5", folders: ["/zero"], members: [member("a1")], archived: 0 },
    ],
    agents: ["a1"],
  },
  {
    name: "a channel with a bad folder list gives nothing",
    channels: [
      { id: "c1", folders: ["/a", ""], members: [member("a1")] },
      { id: "c2", folders: ["/a", 7], members: [member("a1")] },
      { id: "c3", folders: ["/1", "/2", "/3", "/4", "/5", "/6", "/7", "/8", "/9"], members: [member("a1")] },
      { id: "c4", folders: { first: "/a" }, members: [member("a1")] },
      { id: "c5", folders: [], members: [member("a1")] },
      { id: "c6", members: [member("a1")] },
      { id: "c7", folders: [long], members: [member("a1")] },
      { id: "c8", folders: [`${long}x`], members: [member("a1")] },
      { id: "c9", folders: ["/1", "/2", "/3", "/4", "/5", "/6", "/7", "/8"], members: [member("a2")] },
    ],
    agents: ["a1", "a2"],
  },
  {
    name: "only string agent ids of member objects count",
    channels: [
      {
        id: "c1",
        folders: ["/team"],
        members: [member("a1"), member(42), "a2", null, [member("a3")], { name: "no id" }, member("a1"), member("a4")],
      },
      { id: "c2", folders: ["/other"], members: { a5: member("a5") } },
      { id: "c3", folders: ["/third"] },
    ],
    agents: ["a1", "a2", "a3", "a4", "a5"],
  },
  {
    name: "a repeated folder inside one channel is kept twice, as in TypeScript",
    channels: [
      { id: "c1", folders: ["/dup", "/dup", "/x"], members: [member("a1")] },
      { id: "c2", folders: ["/x", "/dup", "/y"], members: [member("a1")] },
    ],
    agents: ["a1"],
  },
  {
    // `JSON.stringify` stores the lone surrogate as an escape; JS reads it back, so the channel counts.
    name: "a path with a lone surrogate keeps its channel",
    channels: [{ id: "c1", folders: ["/ok", "/bad\ud800"], members: [member("a1")] }],
    agents: ["a1"],
  },
  {
    name: "paths are kept as written",
    channels: [
      {
        id: "c1",
        folders: ["relative/path", "/trailing/", "C:\\Users\\Ann\\Work", "/café/naïve"],
        members: [member("a1")],
      },
    ],
    agents: ["a1"],
  },
];

function record(testCase: Case) {
  const connection = new DatabaseSync(":memory:");
  connection.exec(CHANNEL_SCHEMA_SQL);
  const insert = connection.prepare("INSERT INTO projection_channels (channel_id, channel_json) VALUES (?, ?)");
  const rows = testCase.channels.map((channel, index) => {
    const json = JSON.stringify(channel);
    insert.run(`row-${index}`, json);
    return json;
  });
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: memberFolders reads only `connection` of the database.
  const store = new ChannelStore({ connection } as unknown as CodeBotDatabase);
  const folders = Object.fromEntries(testCase.agents.map((agentId) => [agentId, [...store.memberFolders(agentId)]]));
  connection.close();
  return { name: testCase.name, rows, folders };
}

const out = join(dirname(fileURLToPath(import.meta.url)), "../tests/fixtures/channel-folders.json");
writeFileSync(out, `${JSON.stringify({ format: 1, source: "recorded", cases: cases.map(record) }, null, 2)}\n`);
console.log(`Wrote ${cases.length} channel folder cases to ${out}`);
