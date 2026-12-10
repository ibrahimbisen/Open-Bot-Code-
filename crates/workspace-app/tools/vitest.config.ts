// biome-ignore-all lint: fixture recorder config, run by hand.
// The recorders of crates/workspace-app run in vitest (Node, as Electron's main process: libuv's sorted `readdir`,
// V8's `localeCompare`), with `electron` mocked in the recorder.
//   PATH=<node 24>/bin:$PATH node_modules/.bin/vitest run --config crates/workspace-app/tools/vitest.config.ts
import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

export default defineConfig({
  root: fileURLToPath(new URL("../../..", import.meta.url)),
  test: {
    environment: "node",
    include: ["crates/workspace-app/tools/record-*.test.ts"],
    testTimeout: 120_000,
  },
});
