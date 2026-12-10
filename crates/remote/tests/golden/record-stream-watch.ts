// Records `remoteDesktopStreamWatchScript` (src/main/remote-desktop-stream-watch.ts) for tests/stream_watch.rs.
// Run from the repo: $OBC/tools/heavy.sh node_modules/.bin/tsx crates/remote/tests/golden/record-stream-watch.ts
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { remoteDesktopStreamWatchScript } from "../../../../src/main/remote-desktop-stream-watch";

const servers = ["local", "srv-6f1c2a", 'quote"back\\slash', "line\nbreak\ttab\u0001", "unicode-é-😀- "];
const cases = servers.flatMap((serverId) =>
  [false, true].map((switchesEncoder) => ({
    serverId,
    switchesEncoder,
    script: remoteDesktopStreamWatchScript(serverId, switchesEncoder),
  })),
);
writeFileSync(
  join(import.meta.dirname, "golden-stream-watch.json"),
  `${JSON.stringify({ recordedWith: "remoteDesktopStreamWatchScript (tsx)", cases }, null, 1)}\n`,
);
console.log(`${cases.length} cases`);
