// biome-ignore-all lint: fixture recorder script, run by hand.
// Writes tests/fixtures/ts-store.db with the REAL TypeScript store (packages/whatsapp/src/auth-store.ts) and
// tests/fixtures/ts-store.json with what the Rust store must read back from it. No network.
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/whatsapp/tools/record-store.ts
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { WhatsAppAuthStore } from "../../../packages/whatsapp/src/auth-store";
import { BufferJSON, proto } from "../../../packages/whatsapp/vendor/baileys/src/index";

const here = dirname(fileURLToPath(import.meta.url));
const fixtures = join(here, "..", "tests", "fixtures");
mkdirSync(fixtures, { recursive: true });
const path = join(fixtures, "ts-store.db");
for (const suffix of ["", "-wal", "-shm", "-journal"]) rmSync(`${path}${suffix}`, { force: true });

const key = new Uint8Array(32).fill(7);
const now = 1_900_000_000_000;
const store = WhatsAppAuthStore.open({ path, key, now: () => now });
store.creds.me = { id: "15550001111:7@s.whatsapp.net", lid: "999888777666555:7@lid", name: "Shop" };
store.creds.registered = true;
store.saveCreds();
const session = Buffer.from("a session record");
await store.state.keys.set({
  session: { "15559990000.0": session },
  "lid-mapping": { "15559990000": "777000111", "777000111_reverse": "15559990000" },
  "pre-key": { "5": { public: Buffer.alloc(32, 1), private: Buffer.alloc(32, 2) } },
});
const outbound = proto.Message.create({ conversation: "kept for retries" });
store.putOutbound("OUT1", outbound);
store.journal({ dedupKey: "15559990000@s.whatsapp.net:IN1", payload: '{"message":"x"}', receivedAt: now });
store.putPost("POST1", { chatJid: "120363000000000001@g.us", threadKey: "T1" });
store.setMeta("wa-version", "[2,3000,1]");
const creds = JSON.parse(JSON.stringify(store.creds, BufferJSON.replacer));
store.close();
for (const suffix of ["-wal", "-shm", "-journal"]) rmSync(`${path}${suffix}`, { force: true });

writeFileSync(
  join(fixtures, "ts-store.json"),
  `${JSON.stringify(
    {
      note: "Written by crates/whatsapp/tools/record-store.ts from packages/whatsapp/src/auth-store.ts.",
      key: Buffer.from(key).toString("hex"),
      now,
      creds,
      session: session.toString("base64"),
      outbound: Buffer.from(proto.Message.encode(outbound).finish()).toString("base64"),
    },
    null,
    1,
  )}\n`,
);
console.log("wrote", path);
