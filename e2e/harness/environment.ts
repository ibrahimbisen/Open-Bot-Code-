import { existsSync } from "node:fs";
import { chmod, mkdir, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import type { FlagProfile } from "./flags";
import { NODE_BIN, REPO } from "./paths";
import { sharedTestPaths } from "./save-dialog-hook";

export interface SessionFolders {
  root: string;
  home: string;
  profile: string;
  registry: string;
  workspace: string;
  bin: string;
  codexHome: string;
}

export const FAKE_CODEX_SCRIPT = join(REPO, "e2e", "fixtures", "fake-codex.cjs");
export const FAKE_CLAUDE_SCRIPT = join(REPO, "e2e", "fixtures", "fake-claude.cjs");
export const FAKE_ACP_SCRIPT = join(REPO, "e2e", "fixtures", "fake-acp.cjs");

export interface ProviderFakes {
  claude: string;
  kimi: string;
  customAcp: string;
  claudeLog: string;
  acpLog: string;
}

const KEPT_VARIABLES = ["PATH", "TMPDIR", "USER", "LOGNAME", "SHELL", "LANG", "LC_ALL", "TERM", "SYSTEMROOT", "WINDIR"];

export function chromeRoot(): string | null {
  const configured = process.env.CODEBOT_E2E_CHROME_ROOT?.trim();
  if (configured) return configured;
  const shared = join(homedir(), "Developer", "browser-test-root", "chrome");
  return existsSync(shared) ? shared : null;
}

export async function makeFolders(root: string): Promise<SessionFolders> {
  const folders: SessionFolders = {
    root,
    home: join(root, "home"),
    profile: join(root, "profile"),
    registry: join(root, "registry"),
    workspace: join(root, "workspace"),
    bin: join(root, "bin"),
    codexHome: join(root, "codex-home"),
  };
  for (const folder of Object.values(folders)) await mkdir(folder, { recursive: true });
  return folders;
}

export async function writeCodexLauncher(folders: SessionFolders): Promise<string> {
  if (process.platform === "win32") {
    const launcher = join(folders.bin, "codex.cmd");
    await writeFile(launcher, `@"${NODE_BIN}" "${FAKE_CODEX_SCRIPT}" %*\r\n`);
    return launcher;
  }
  const launcher = join(folders.bin, "codex");
  await writeFile(launcher, `#!/bin/sh\nexec "${NODE_BIN}" "${FAKE_CODEX_SCRIPT}" "$@"\n`);
  await chmod(launcher, 0o755);
  return launcher;
}

async function writeNodeLauncher(
  folders: SessionFolders,
  name: string,
  script: string,
  env: Record<string, string>,
): Promise<string> {
  if (process.platform === "win32") {
    const launcher = join(folders.bin, `${name}.cmd`);
    await mkdir(dirname(launcher), { recursive: true });
    const sets = Object.entries(env)
      .map(([key, value]) => `@set "${key}=${value}"\r\n`)
      .join("");
    await writeFile(launcher, `${sets}@"${NODE_BIN}" "${script}" %*\r\n`);
    return launcher;
  }
  const launcher = join(folders.bin, name);
  await mkdir(dirname(launcher), { recursive: true });
  const exports = Object.entries(env)
    .map(([key, value]) => `export ${key}=${JSON.stringify(value)}\n`)
    .join("");
  await writeFile(launcher, `#!/bin/sh\n${exports}exec "${NODE_BIN}" "${script}" "$@"\n`);
  await chmod(launcher, 0o755);
  return launcher;
}

export async function writeProviderFakes(
  folders: SessionFolders,
  logs: { claude: string; acp: string },
): Promise<ProviderFakes> {
  return {
    claude: await writeNodeLauncher(folders, "claude", FAKE_CLAUDE_SCRIPT, { CODEBOT_E2E_CLAUDE_LOG: logs.claude }),
    kimi: await writeNodeLauncher(folders, "kimi", FAKE_ACP_SCRIPT, {
      CODEBOT_E2E_ACP_LOG: logs.acp,
      CODEBOT_E2E_ACP_LABEL: "kimi",
    }),
    customAcp: await writeNodeLauncher(folders, join("custom-agent", "kimi"), FAKE_ACP_SCRIPT, {
      CODEBOT_E2E_ACP_LOG: logs.acp,
      CODEBOT_E2E_ACP_LABEL: "custom",
    }),
    claudeLog: logs.claude,
    acpLog: logs.acp,
  };
}

export async function writeChildLauncher(folders: SessionFolders, electron: string, proxyUrl: string): Promise<string> {
  const launcher = join(folders.bin, "codebot-e2e-electron");
  const switches = `--use-mock-keychain --proxy-server=${proxyUrl}`;
  await writeFile(
    launcher,
    `#!/bin/sh\nif [ -n "$ELECTRON_RUN_AS_NODE" ]; then exec "${electron}" "$@"; fi\nexec "${electron}" "$@" ${switches}\n`,
  );
  await chmod(launcher, 0o755);
  return launcher;
}

export interface EnvironmentInput {
  folders: SessionFolders;
  profile: FlagProfile;
  binaryOverrides: Record<string, string>;
  rendererUrl: string;
  codexLauncher: string;
  codexLog: string;
  providers: ProviderFakes;
  proxyUrl: string;
  messagingMockOrigin?: string;
}

export function appEnvironment(input: EnvironmentInput): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = {};
  for (const name of KEPT_VARIABLES) {
    const value = process.env[name];
    if (value !== undefined) env[name] = value;
  }
  const systemPath = process.platform === "win32" ? (process.env.PATH ?? "") : "/usr/bin:/bin:/usr/sbin:/sbin";
  env.PATH = [input.folders.bin, systemPath].join(process.platform === "win32" ? ";" : ":");
  env.HOME = input.folders.home;
  if (process.platform === "win32") env.USERPROFILE = input.folders.home;
  env.LANG = env.LANG || "en_US.UTF-8";
  env.CODEBOT_APP_VARIANT = "dev";
  env.CODEBOT_DEV_WINDOW_FOCUS = "background";
  env.CODEBOT_DEV_REGISTRY_DIR = input.folders.registry;
  env.CODEBOT_DEV_REMOTE_ROLE = "none";
  env.ELECTRON_RENDERER_URL = input.rendererUrl;
  env.CODEBOT_CODEX_PATH = input.codexLauncher;
  env.CODEX_HOME = input.folders.codexHome;
  env.CODEBOT_E2E_CODEX_LOG = input.codexLog;
  env.CODEBOT_CLAUDE_PATH = input.providers.claude;
  env.CLAUDE_SECURESTORAGE_CONFIG_DIR = join(input.folders.home, ".claude");
  env.CODEBOT_KIMI_PATH = input.providers.kimi;
  const chrome = chromeRoot();
  if (chrome) env.CODEBOT_CHROME_ROOT = chrome;
  env.CODEBOT_CHROME_DOWNLOAD = "0";
  env.CODEBOT_BROWSER_SYSTEM = "0";
  env.RUST_BACKTRACE = "1";
  for (const name of ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"]) {
    env[name] = input.proxyUrl;
  }
  env.NO_PROXY = "127.0.0.1,localhost,::1";
  env.no_proxy = env.NO_PROXY;
  env.NODE_USE_ENV_PROXY = "1";
  if (input.messagingMockOrigin) env.CODEBOT_MESSAGING_TEST_ORIGIN = input.messagingMockOrigin;
  Object.assign(env, sharedTestPaths(input.folders.root));
  Object.assign(env, input.binaryOverrides, input.profile.flags);
  return env;
}
