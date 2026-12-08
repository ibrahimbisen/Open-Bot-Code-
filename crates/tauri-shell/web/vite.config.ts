// Vite config for the Tauri shell spike. Builds the existing SolidJS renderer (plus the spike entry)
// WITHOUT electron-vite. Workspace packages (@codebot/*) are not linked in node_modules of this worktree,
// so they are aliased from each package.json "exports" map.
import { readdirSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import solidPlugin from "@solidjs/vite-plugin";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vite";
import { lazyLanguageCatalogs } from "../../../packages/i18n/src/vite-plugin";

const here = dirname(fileURLToPath(import.meta.url));
const repo = resolve(here, "../../..");

function workspaceAliases() {
  const aliases: { find: RegExp; replacement: string }[] = [];
  for (const pkg of readdirSync(resolve(repo, "packages"))) {
    if (pkg === "whatsapp") continue;
    const manifest = JSON.parse(readFileSync(resolve(repo, "packages", pkg, "package.json"), "utf8"));
    for (const [key, target] of Object.entries<unknown>(manifest.exports ?? {})) {
      if (typeof target !== "string") continue;
      const name = key === "." ? manifest.name : `${manifest.name}/${key.slice(2)}`;
      const escaped = name.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&");
      aliases.push({ find: new RegExp(`^${escaped}$`), replacement: resolve(repo, "packages", pkg, target) });
    }
  }
  return aliases;
}

export default defineConfig({
  root: here,
  base: "./",
  define: { __CODEBOT_PERF_PROBES__: "false" },
  plugins: [solidPlugin({ performanceTracks: false }), tailwindcss({ optimize: false }), lazyLanguageCatalogs()],
  optimizeDeps: { exclude: ["@norbert_bodziony/bloub", "@norbert_bodziony/bloub/plush"] },
  resolve: {
    dedupe: ["solid-js", "@solidjs/web"],
    alias: [
      // The preload bundle imports "electron"; in Tauri it gets the invoke/event shim.
      { find: /^electron$/, replacement: resolve(here, "src/electron-shim.ts") },
      ...workspaceAliases(),
    ],
  },
  server: { port: 5199, strictPort: true, fs: { allow: [repo, "/Users/ibrahimbisen"] } },
  build: { outDir: resolve(here, "dist"), emptyOutDir: true, target: "safari16", chunkSizeWarningLimit: 6000 },
});
