// Records the REAL TS parseBrowserProxyAddress / browserProxyName / browserProfileName / agentBrowserSessionKey results
// for a fixed list of inputs. Usage (repo root): bun run --tsconfig-override crates/browser/tools/tsconfig.json crates/browser/tools/ts-proxy-cases.ts <outFile>
import type { AvatarHue } from "../../../packages/contracts/src/ipc-agent-identity";
import { browserProfileName, nextBrowserProfileHue } from "../../../packages/contracts/src/ipc-browser-profiles";
import {
  type BrowserProxyNameParts,
  browserProxyName,
  parseBrowserProxyAddress,
} from "../../../packages/contracts/src/ipc-browser-proxies";
import { agentBrowserSessionKey } from "../../../src/backend/browser-state";

const addresses = [
  "example.com:8080",
  "http://example.com",
  "https://Example.COM:8443/",
  "socks5://h.test",
  "socks5://user:pass@h.test:1081",
  "socks5://us%40er:p%3Ass@h.test",
  "h.test:8080:user:pa:ss",
  "h.test:8080:user:pass",
  "user@h.test:3128",
  "user:@h.test:3128",
  ":pass@h.test:3128",
  "http://[::1]:3128",
  "[2001:db8::1]:1080",
  "socks4://h.test",
  "ftp://h.test",
  "h.test",
  "http://h.test:0",
  "http://h.test:65536",
  "http://h.test:65535",
  "a b.test:80",
  "",
  "   ",
  "-bad.test:80",
  "bad-.test:80",
  "h.test:80/",
  "http://h.test:80/path",
  "http://u:p:q@h.test:80",
  "HTTP://U:P@H.TEST",
  `socks5://${"u".repeat(256)}:p@h.test`,
  `socks5://${"é".repeat(128)}:p@h.test`,
  "1.2.3.4:1080",
  "http://user%zz:p@h.test",
];
const names = [" Work ", "", "   ", "x".repeat(60), "x".repeat(61), "é".repeat(60)];
const nameParts: BrowserProxyNameParts[] = [
  { id: "1", scheme: "http", host: "h.test", port: 80, username: null },
  { id: "2", scheme: "http", host: "h.test", port: 8080, username: null },
  { id: "3", scheme: "socks5", host: "h.test", port: 8080, username: "u" },
  { id: "4", scheme: "socks5", host: "h.test", port: 8080, username: "v" },
  { id: "5", scheme: "socks5", host: "other.test", port: 1080, username: null },
];
const hues: AvatarHue[][] = [[], [215, 215, 30], [215, 30, 150, 320, 55, 185, 245, 0], [0, 0, 0], [215]];
await Bun.write(
  process.argv[2] ?? "proxy-cases.json",
  JSON.stringify(
    {
      addresses: addresses.map((input) => ({ input, parsed: parseBrowserProxyAddress(input) })),
      names: names.map((input) => ({ input, name: browserProfileName(input) })),
      proxyNames: nameParts.map((p) => ({ id: p.id, name: browserProxyName(p, nameParts) })),
      hues: hues.map((used) => ({ used, next: nextBrowserProfileHue(used) })),
      sessionKeys: ["agent-1", "browser-profile:abc", ""].map((id) => ({ id, key: agentBrowserSessionKey(id) })),
    },
    null,
    2,
  ),
);
