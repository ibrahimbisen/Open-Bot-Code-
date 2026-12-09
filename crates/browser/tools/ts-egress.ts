// Reference run of the REAL TS isBrowserEgressTargetHost over a host list.
// Usage (repo root): bun run --tsconfig-override crates/browser/tools/tsconfig.json crates/browser/tools/ts-egress.ts crates/browser/tests/golden/egress-hosts.ts.json
import { writeFileSync } from "node:fs";
import { isBrowserEgressTargetHost } from "../../../packages/contracts/src/team-protocol/browser-egress-v1";

const hosts = [
  "example.com", "a", "a-b.c_d.e", "example.com.", "10.0.0.1", "::1", "fe80::1", "_x", "1.2.3", ".", "A.B", "", "-a.com",
  "a..b", ".a", "a b", "a/b", "ünï.com", "example.com..", "a.com:80", "[::1]", "g.com!", "abc.def", "deadbeef", "dead:beef::1",
  "xyz-.com", "a-.b", "a".repeat(63), "a".repeat(64), "a".repeat(253), "a".repeat(254), `${"a".repeat(63)}.${"b".repeat(63)}.${"c".repeat(63)}.${"d".repeat(60)}`,
  "1.2.3.4.5", "0x7f.1", "localhost", "LOCALHOST", "a_b", "-", "_", "a.-b", "a.b-", "1e3.com", "::ffff:1.2.3.4", "g::1", "12:34", "..", "a.", "a.b.",
];
writeFileSync(process.argv[2] as string, JSON.stringify(hosts.map((host) => ({ host, ok: isBrowserEgressTargetHost(host) })), null, 1));
console.log(hosts.length);
