// Records TS behaviour for the Rust conformance tests. Run from the repo root: bun crates/os/tests/golden/record.mjs
import { createCipheriv, pbkdf2Sync } from "node:crypto";
import { writeFileSync } from "node:fs";
import { providerTrees, parsePsOutput, deviceClass } from "../../../../src/main/resource-summary.ts";

const out = new URL("./golden.json", import.meta.url);

// obk1 exactly as secret-storage-cipher.ts encrypt() builds it.
const key = Buffer.alloc(32, 5);
const iv = Buffer.alloc(12, 3);
const cipher = createCipheriv("aes-256-gcm", key, iv);
const encrypted = Buffer.concat([cipher.update("tok-123 ünï", "utf8"), cipher.final()]);
const obk1 = Buffer.concat([Buffer.from("obk1", "ascii"), iv, cipher.getAuthTag(), encrypted]);

// Chromium macOS os_crypt as Electron safeStorage writes it.
const macKey = pbkdf2Sync("fixture-keychain-password", "saltysalt", 1003, 16, "sha1");
const mac = createCipheriv("aes-128-cbc", macKey, Buffer.alloc(16, 0x20));
const macBlob = Buffer.concat([Buffer.from("v10"), mac.update("mac secret", "utf8"), mac.final()]);

const ps = [
  "    1     0  1000  0:01.00 /sbin/launchd",
  "  100     1 50000 1:00.00 /Applications/App.app/Contents/MacOS/App",
  "  200   100 20000 0:10.00 /usr/local/bin/claude",
  "  201   200  3000 0:02.50 node",
  "  300   100  9000 2-01:00:00 /opt/bin/Codex.exe",
  "  400   100  1500 0:00.20 some tool with spaces",
  "  500   100   abc 0:00.20 broken",
  "  600   100  1500 1:2:3:4 badtime",
  "",
].join("\n");
const processes = parsePsOutput(ps);
const previous = new Map([[200, 5], [201, 1], [300, 100]]);
const tree = providerTrees({
  processes,
  rootPid: 100,
  excludedPids: new Set([400]),
  registry: new Map([[201, "opencode"]]),
  previousCpuSeconds: previous,
  elapsedSeconds: 60,
});
const first = providerTrees({ processes, rootPid: 100, excludedPids: new Set(), registry: new Map(), previousCpuSeconds: null, elapsedSeconds: 60 });
const device = [
  deviceClass({ totalMemoryBytes: 8 * 1024 ** 3, cpuCount: 4, arch: "arm64", server: false }),
  deviceClass({ totalMemoryBytes: 17 * 1024 ** 3, cpuCount: 12, arch: "ia32", server: true }),
  deviceClass({ totalMemoryBytes: 128 * 1024 ** 3, cpuCount: 32, arch: "x64", server: false }),
];
const view = (r) => ({
  usage: r.usage,
  cpuSeconds: Object.fromEntries([...r.cpuSeconds].sort((a, b) => a[0] - b[0])),
});
writeFileSync(
  out,
  JSON.stringify(
    {
      obk1: { keyByte: 5, ivByte: 3, plain: "tok-123 ünï", blob: obk1.toString("base64") },
      mac: { password: "fixture-keychain-password", plain: "mac secret", blob: macBlob.toString("base64") },
      ps: { text: ps, processes, tree: view(tree), first: view(first), device },
    },
    null,
    2,
  ),
);
console.log("wrote", out.pathname);
