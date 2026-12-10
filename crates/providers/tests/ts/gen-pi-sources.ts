// biome-ignore-all lint: fixture recorder script, run by hand.
// Writes the Pi extension sources of the TS client (pi-mcp.ts, pi-key-providers.ts, pi-custom-endpoints.ts) to
// crates/providers/src/pi/sources/<name>.txt, where the Rust client includes them. The sources are the files the TS
// functions write, so the Rust files are the same bytes (`.txt`, so that biome does not format them).
// Run: bun crates/providers/tests/ts/gen-pi-sources.ts
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { Effect } from "effect";
import { runCauseEffect } from "../../../../src/backend/effect-boundary";
import { LocalMcpBridge } from "../../../../src/backend/local-mcp-bridge";
import { createPiCustomEndpointExtension } from "../../../../src/backend/pi-custom-endpoints";
import { createPiKeyExtension } from "../../../../src/backend/pi-key-providers";
import { createPiMcpExtension } from "../../../../src/backend/pi-mcp";

const here = import.meta.dirname;
const out = resolve(here, "../../src/pi/sources");
const data = resolve(process.env.OBC ?? resolve(here, "../../../../.."), "data/pi-client");
mkdirSync(data, { recursive: true });
const dir = mkdtempSync(join(data, "gen-"));
mkdirSync(out, { recursive: true });
const keep = (name: string, path: string) => writeFileSync(join(out, `${name}.txt`), readFileSync(path));
try {
  const bridge = new LocalMcpBridge();
  const local = await runCauseEffect(
    bridge.createSession(
      "gen",
      [],
      () => null,
      () => Effect.die("no tool calls"),
    ),
  );
  const mcp = await runCauseEffect(createPiMcpExtension({}, local, dir));
  local.close();
  await runCauseEffect(bridge.close());
  keep("mcp.mjs", mcp.path);
  for (const provider of ["inception", "deepseek", "openrouter"] as const) {
    const key = await runCauseEffect(createPiKeyExtension(provider, "fixture-key", dir));
    keep(`${provider}.mjs`, key.path);
  }
  const endpoints = await runCauseEffect(
    createPiCustomEndpointExtension(
      [
        {
          id: "e",
          name: "E",
          baseUrl: "http://127.0.0.1:1/v1",
          apiKey: null,
          headers: [],
          models: [{ id: "m", name: "M" }],
        },
      ],
      dir,
    ),
  );
  if (!endpoints) throw new Error("no custom endpoint extension");
  keep("custom-endpoints.mjs", endpoints.path);
  console.log(`wrote ${out}`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
