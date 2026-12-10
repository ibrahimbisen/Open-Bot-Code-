import { resolve } from "node:path";
import type { Plugin, UserConfig } from "vite";
import shellConfig from "../../crates/tauri-shell/web/vite.config.ts";

const REPO = resolve(import.meta.dirname, "../..");

const VARIANTS: Record<string, { file: string; from: string; to: string }> = {
  projects: {
    file: resolve(REPO, "src/renderer/src/WorkspaceShell.tsx"),
    from: "const projectShell = false;",
    to: "const projectShell = true;",
  },
  people: {
    file: resolve(REPO, "crates/tauri-shell/web/src/main.tsx"),
    from: "renderApp: () => <App />",
    to: "renderApp: () => <App peopleEnabled />",
  },
};

function variantPlugin(names: string[]): Plugin {
  const chosen = names.map((name) => {
    const variant = VARIANTS[name];
    if (!variant) throw new Error(`Unknown variant ${name}; use ${Object.keys(VARIANTS).join(", ")}.`);
    return variant;
  });
  return {
    name: "codebot-webkit-variant",
    enforce: "pre",
    transform(code, id) {
      const path = id.split("?")[0];
      let next = code;
      for (const variant of chosen) {
        if (path !== variant.file) continue;
        if (!next.includes(variant.from)) throw new Error(`${variant.file} no longer has ${variant.from}`);
        next = next.replace(variant.from, variant.to);
      }
      return next === code ? null : { code: next, map: null };
    },
  };
}

const names = (process.env.CODEBOT_WEBKIT_VARIANT ?? "")
  .split(",")
  .map((part) => part.trim())
  .filter(Boolean);

const config: UserConfig = { ...shellConfig, plugins: [variantPlugin(names), ...(shellConfig.plugins ?? [])] };

export default config;
