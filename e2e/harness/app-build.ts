import { existsSync, readFileSync } from "node:fs";
import { mkdir, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { resolveConfig } from "electron-vite";
import { build, createServer, type InlineConfig, type ViteDevServer } from "vite";
import { APP_OUT, REPO, VITE_CACHE } from "./paths";

export interface RendererServer {
  url: string;
  close(): Promise<void>;
}

export const MAIN_ENTRY = join(APP_OUT, "main", "start.js");
export const APP_DIR = APP_OUT;
const BUILD_STAMP = join(APP_OUT, "e2e-build.json");

async function writeAppPackage(): Promise<void> {
  const repoPackage: { name?: string; productName?: string; version?: string } = JSON.parse(
    readFileSync(join(REPO, "package.json"), "utf8"),
  );
  const appPackage = {
    name: repoPackage.name,
    productName: repoPackage.productName,
    version: repoPackage.version,
    main: "main/start.js",
    type: "module",
    private: true,
  };
  await writeFile(join(APP_OUT, "package.json"), `${JSON.stringify(appPackage, null, 2)}\n`);
}

async function resolvedConfigs(): Promise<{ main: InlineConfig; preload: InlineConfig; renderer: InlineConfig }> {
  process.chdir(REPO);
  process.env.NODE_ENV_ELECTRON_VITE = "development";
  const resolved = await resolveConfig(
    { root: REPO, mode: "development", logLevel: "warn", build: { outDir: APP_OUT } },
    "serve",
    "development",
  );
  const config = resolved.config;
  if (!config) throw new Error("electron.vite.config.ts gave no config.");
  const { main, preload, renderer } = config;
  if (!main || !preload || !renderer)
    throw new Error("electron.vite.config.ts has no main, preload or renderer config.");
  return { main, preload, renderer };
}

function withoutWatch(config: InlineConfig): InlineConfig {
  return { ...config, logLevel: "warn", build: { ...config.build, watch: null } };
}

export async function buildMainAndPreload(): Promise<{ builtAt: string; ms: number }> {
  const started = Date.now();
  await rm(APP_OUT, { recursive: true, force: true });
  await mkdir(APP_OUT, { recursive: true });
  const { main, preload } = await resolvedConfigs();
  await build(withoutWatch(main));
  await build(withoutWatch(preload));
  if (!existsSync(MAIN_ENTRY)) throw new Error(`The main build has no ${MAIN_ENTRY}.`);
  await writeAppPackage();
  const stamp = { builtAt: new Date().toISOString(), ms: Date.now() - started };
  await writeFile(BUILD_STAMP, `${JSON.stringify(stamp, null, 2)}\n`);
  return stamp;
}

export async function startRenderer(port: number): Promise<RendererServer> {
  const { renderer } = await resolvedConfigs();
  const config: InlineConfig = {
    ...renderer,
    logLevel: "error",
    clearScreen: false,
    cacheDir: VITE_CACHE,
    server: { ...renderer.server, host: "127.0.0.1", port, strictPort: true, hmr: false, watch: null },
  };
  const server: ViteDevServer = await createServer(config);
  await server.listen();
  return {
    url: `http://127.0.0.1:${port}`,
    close: () => server.close(),
  };
}
