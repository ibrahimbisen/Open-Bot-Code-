// Records `ticketSignalHome` of the TS contract for `tests/signal_home.rs`:
//   $OBC/tools/heavy.sh bun crates/team-webrtc/tests/ts/record-signal-home.ts
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { ticketSignalHome } from "../../../../packages/contracts/src/signal-protocol/ticket";

const url = (json: string) => Buffer.from(json, "utf8").toString("base64url");
const latin1 = (bytes: number[]) => Buffer.from(bytes).toString("base64url");
const tickets = [
  `h.${url('{"signal":"eu-west-1"}')}.s`,
  `h.${url('{"signal":"us-east","sessionId":"x"}')}.s`,
  `h.${url('{"signal":""}')}.s`,
  `h.${url('{"signal":1}')}.s`,
  `h.${url('{"signal":null}')}.s`,
  `h.${url("[1,2]")}.s`,
  `h.${url('"text"')}.s`,
  `h.${url('{"signal":"émile"}')}.s`,
  `h.${latin1([0x7b, 0x22, 0x73, 0x69, 0x67, 0x6e, 0x61, 0x6c, 0x22, 0x3a, 0x22, 0xe9, 0x22, 0x7d])}.s`,
  `h.${url('{"signal":"a\\u00e9b"}')}.s`,
  `h.${Buffer.from('{"signal":"padded"}').toString("base64")}.s`,
  `h.${url('{"signal":"x"}')}=.s`,
  "h..s",
  "h",
  "",
  "h.!!!!.s",
  "h.abcde.s",
  `h. ${url('{"signal":"space"}')}.s`,
  `h.${url('{"signal":"a","signal":"b"}')}.s`,
  `h.${url(' {"signal":"ws"} ')}.s`,
  `h.${url('{"signal":"one"}')}`,
];
const cases = tickets.map((ticket) => ({ ticket, home: ticketSignalHome(ticket) }));
const out = join(import.meta.dirname, "../fixtures/signal-home.json");
writeFileSync(out, `${JSON.stringify(cases, null, 2)}\n`);
console.log(`${cases.length} cases -> ${out}`);
