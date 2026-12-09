// Reference run of the REAL TS browser-identity functions over case matrices.
// Usage (repo root): bun run --tsconfig-override crates/browser/tools/tsconfig.json crates/browser/tools/ts-identity.ts crates/browser/tests/golden/identity.ts.json
import { writeFileSync } from "node:fs";
import {
  BrowserHintRequests,
  browserClientHints,
  browserHighEntropyClientHints,
  browserRequestUserAgent,
  sessionBrowserUserAgent,
} from "../../../src/backend/browser-identity";

const mac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko)";
const agents = [
  `${mac} CodeBot/1.2.3 Chrome/158.0.8127.107 Electron/40.1.0 Safari/537.36`,
  `${mac} Chrome/158.0.8127.107 Safari/537.36`,
  `${mac} Chrome/158.0.0.0 Safari/537.36`,
  `${mac} Chrome/158 Safari/537.36`,
  `${mac} Chrome/158. Safari/537.36`,
  `${mac} Chrome/158.1 Safari/537.36`,
  `${mac} Chrome/ Safari/537.36`,
  `${mac} Electron/ Chrome/9.9.9`,
  `${mac} Electron/1 CodeBot/2 Chrome/10.20.30.40`,
  `${mac}\tElectron/1.0 CodeBot/2.0 Chrome/10.2.3`,
  "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.6723.58 Safari/537.36 Edg/130.0.0.0",
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/99.0.4844.82 Chrome/100.1.2.3",
  "",
  "Chrome/1.2.3",
  " Chrome/1.2.3",
  "x Electron/1.0",
  "xElectron/1.0 Chrome/1.0.0",
];
const sessionAgents = agents.map((agent) => ({ agent, out: sessionBrowserUserAgent(agent) }));

const urls = [
  "https://accounts.google.com/signin",
  "https://accounts.google.com./signin",
  "https://accounts.google.com../signin",
  "https://ACCOUNTS.google.com/",
  "https://example.com/",
  "https://accounts.google.com.evil.test/",
  "not a url",
  "http://accounts.google.com:8080/x",
];
const requestAgents = urls.flatMap((url) => agents.slice(0, 4).map((agent) => ({ url, agent, out: browserRequestUserAgent(url, agent, "40.1.0") })));

const platforms = ["darwin", "win32", "linux", "freebsd"] as const;
const versions = ["158.0.8127.107", "100.0.0.0", "99.1.2.3", "57.0", "0.0.0.0", "130", "131.0.6778.86", "132.0.1.2", "133.0.0.0"];
const hints = versions.flatMap((chromeVersion) =>
  platforms.map((platform) => ({
    chromeVersion,
    platform,
    out: browserClientHints(chromeVersion, platform as NodeJS.Platform),
  })),
);
const systems = ["15.2.0", "15.2", "15", "14.6.1", "10.15.7", "", "x", "15.x", "15.2.x", "1.2.3.4", "6.8.0-45-generic", "10.0.22631"];
const high = versions.slice(0, 4).flatMap((chromeVersion) =>
  platforms.flatMap((platform) =>
    ["arm64", "x64", "ia32"].flatMap((arch) =>
      systems.map((systemVersion) => ({
        chromeVersion,
        platform,
        arch,
        systemVersion,
        out: browserHighEntropyClientHints({ chromeVersion, platform: platform as NodeJS.Platform, arch, systemVersion }),
      })),
    ),
  ),
);

// Accept-CH tracking: a seeded scenario.
const requests = new BrowserHintRequests();
const steps: unknown[] = [];
let seed = 7;
const rnd = (n: number) => {
  seed = (seed * 1103515245 + 12345) & 0x7fffffff;
  return Math.floor(seed / 65536) % n;
};
const headerSets: (Record<string, string[]> | undefined)[] = [
  undefined,
  {},
  { "Accept-CH": ["Sec-CH-UA-Arch, Sec-CH-UA-Model"] },
  { "accept-ch": ["sec-ch-ua-full-version-list", " Sec-CH-UA-Platform-Version "] },
  { "ACCEPT-CH": [""] },
  { "Accept-CH": [",", " , "] },
  { other: ["x"] },
];
for (let i = 0; i < 700; i++) {
  const origin = `https://h${rnd(600)}.test`;
  if (rnd(3) === 0) {
    const url = `${origin}/${i}`;
    const page = rnd(2) === 0 ? `${origin}/page` : `https://other${rnd(3)}.test/`;
    const got = requests.requested(url, page);
    steps.push({ op: "requested", url, page, out: got ? [...got].sort() : null });
  } else {
    const url = `${origin}/p${i}`;
    const headers = headerSets[rnd(headerSets.length)];
    requests.note(url, headers);
    steps.push({ op: "note", url, headers: headers ?? null });
  }
}
writeFileSync(process.argv[2] as string, JSON.stringify({ sessionAgents, requestAgents, hints, high, steps }, null, 1));
console.log(sessionAgents.length, requestAgents.length, hints.length, high.length, steps.length);
