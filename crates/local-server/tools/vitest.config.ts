// biome-ignore-all lint: parity test config, run by hand.
// The parity test of the local server child: the desktop app's `LocalServers` (Node, as Electron's main process) with
// the Rust probe and with the Electron child's code (tools/ts-child.ts, started by Node with tsx).
//   CODEBOT_LOCAL_SERVER_PROBE_BIN=<target>/debug/codebot-local-server-probe PATH=<node 24>/bin:$PATH \
//     node_modules/.bin/vitest run --config crates/local-server/tools/vitest.config.ts
import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

export default defineConfig({
  root: fileURLToPath(new URL("../../..", import.meta.url)),
  test: {
    environment: "node",
    include: ["crates/local-server/tools/parity.test.ts"],
    testTimeout: 120_000,
    fileParallelism: false,
  },
});
