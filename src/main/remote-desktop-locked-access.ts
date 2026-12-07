import { execFile, spawn as nodeSpawn, type SpawnOptions } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { statSync } from "node:fs";
import { chmod, readFile, rm, writeFile } from "node:fs/promises";
import { basename, dirname, join } from "node:path";
import type { LockedScreenAccessState, LockedScreenAccessStatus } from "@codebot/contracts/ipc";
import { isDynamicRecord } from "@codebot/contracts/runtime-values";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import {
  MAC_LOGIN_WINDOW_AGENT_PLIST,
  MAC_LOGIN_WINDOW_BRIDGE_SCRIPT,
  MAC_LOGIN_WINDOW_STATE_DIRECTORY,
  MAC_LOGIN_WINDOW_SUNSHINE,
  macElevatedCommand,
  macInstallScript,
  macUninstallScript,
  WINDOWS_CURRENT_USER_SID_COMMAND,
  WINDOWS_LOCKED_ACCESS_SERVICE,
  type WindowsLockedAccessLayout,
  windowsElevatedCommand,
  windowsInstallScript,
  windowsLockedAccessLayout,
  windowsUninstallScript,
} from "./remote-desktop-locked-access-scripts";
import type { RemoteDesktopRuntimePaths } from "./remote-desktop-runtime-artifact";
import { RemoteWorkflowError } from "./remote-service-effects";
import { type RemoteRuntimeSpawn, sunshinePasswordHash } from "./sunshine-moonlight-runtime";

export const MAC_LOGIN_WINDOW_SUNSHINE_PORT = 48_300;
const LOGIN_WINDOW_CREDENTIALS_FILE = "remote-desktop-login-window.json";
const WINDOWS_SERVICE_MISSING = 1060;

export interface LockedAccessCommandResult {
  code: number;
  stdout: string;
}

export type LockedAccessRunCommand = (file: string, args: string[]) => Promise<LockedAccessCommandResult>;

export interface LockedAccessRuntimeOptions {
  spawnProcess: RemoteRuntimeSpawn;
  allocateSunshineBasePort?: () => Effect.Effect<number, never>;
  credentials?: { username: string; password: string };
}

interface LoginWindowCredentials {
  version: 1;
  username: string;
  password: string;
  port: number;
}

export interface RemoteDesktopLockedAccessOptions {
  platform: "darwin" | "win32" | "linux";
  runtimePaths: RemoteDesktopRuntimePaths | null;
  windowsServiceExecutable: string | null;
  userDataDirectory: string;
  environment?: Readonly<Record<string, string | undefined>>;
  runCommand?: LockedAccessRunCommand;
  spawnProcess?: RemoteRuntimeSpawn;
  consoleAtLoginWindow?: () => boolean;
}

function runCommand(file: string, args: string[]): Promise<LockedAccessCommandResult> {
  return new Promise((resolve) => {
    execFile(file, args, { windowsHide: true, maxBuffer: 1_048_576 }, (error, stdout) => {
      const code = error ? (typeof error.code === "number" ? error.code : 1) : 0;
      resolve({ code, stdout: String(stdout) });
    });
  });
}

function macConsoleAtLoginWindow(): boolean {
  try {
    return statSync("/dev/console").uid === 0;
  } catch {
    return false;
  }
}

async function fileHash(path: string): Promise<string | null> {
  try {
    return createHash("sha256")
      .update(await readFile(path))
      .digest("hex");
  } catch {
    return null;
  }
}

function isSunshineExecutable(executable: string): boolean {
  return /^sunshine(?:\.exe)?$/iu.test(basename(executable));
}

function decodeLoginWindowCredentials(record: unknown): LoginWindowCredentials | null {
  if (!isDynamicRecord(record)) return null;
  if (record.version !== 1 || typeof record.username !== "string" || typeof record.password !== "string") return null;
  if (typeof record.port !== "number" || !Number.isInteger(record.port)) return null;
  return { version: 1, username: record.username, password: record.password, port: record.port };
}

export class RemoteDesktopLockedAccess {
  readonly #options: RemoteDesktopLockedAccessOptions;
  readonly #run: LockedAccessRunCommand;
  readonly #spawn: RemoteRuntimeSpawn;
  readonly #consoleAtLoginWindow: () => boolean;
  readonly #windowsLayout: WindowsLockedAccessLayout;
  #state: LockedScreenAccessState = "off";
  #loginWindowCredentials: LoginWindowCredentials | null = null;
  #changing = false;

  constructor(options: RemoteDesktopLockedAccessOptions) {
    this.#options = options;
    this.#run = options.runCommand ?? runCommand;
    this.#spawn = options.spawnProcess ?? nodeSpawn;
    this.#consoleAtLoginWindow = options.consoleAtLoginWindow ?? macConsoleAtLoginWindow;
    this.#windowsLayout = windowsLockedAccessLayout(options.environment ?? process.env);
    if (!this.#supported()) this.#state = "unsupported";
  }

  #supported(): boolean {
    const { platform, runtimePaths, windowsServiceExecutable } = this.#options;
    if (!runtimePaths) return false;
    if (platform === "win32") return windowsServiceExecutable !== null;
    return platform === "darwin";
  }

  #snapshot(): LockedScreenAccessStatus {
    return { state: this.#state, platform: this.#options.platform };
  }

  active(): boolean {
    return this.#state === "on";
  }

  allowsLockedScreen(): boolean {
    if (!this.active()) return false;
    if (this.#options.platform === "win32") return true;
    return this.#options.platform === "darwin" && this.#consoleAtLoginWindow();
  }

  runtimeOptions(): LockedAccessRuntimeOptions | null {
    if (!this.active()) return null;
    const spawn = this.#spawn;
    if (this.#options.platform === "win32") {
      const service = this.#windowsLayout.serviceExecutable;
      return {
        spawnProcess: (executable, args, options) =>
          isSunshineExecutable(executable)
            ? spawn(service, ["bridge", ...args], options)
            : spawn(executable, args, options),
      };
    }
    const credentials = this.#loginWindowCredentials;
    if (this.#options.platform !== "darwin" || !credentials || !this.#consoleAtLoginWindow()) return null;
    const state = (name: string) => join(MAC_LOGIN_WINDOW_STATE_DIRECTORY, name);
    return {
      allocateSunshineBasePort: () => Effect.succeed(credentials.port),
      credentials: { username: credentials.username, password: credentials.password },
      spawnProcess: (executable, args, options: SpawnOptions) => {
        if (!isSunshineExecutable(executable)) return spawn(executable, args, options);
        const userState = dirname(args[0] ?? ".");
        return spawn(
          "/bin/sh",
          [
            "-c",
            MAC_LOGIN_WINDOW_BRIDGE_SCRIPT,
            "codebot-login-window",
            state("sunshine-cert.pem"),
            join(userState, "sunshine-cert.pem"),
            state("sunshine-output.log"),
          ],
          options,
        );
      },
    };
  }

  readonly status = Effect.fn("RemoteDesktopLockedAccess.status")(function* (
    this: RemoteDesktopLockedAccess,
  ): Effect.fn.Return<LockedScreenAccessStatus, RemoteWorkflowError> {
    if (!this.#supported()) return this.#snapshot();
    this.#state = yield* Effect.tryPromise({
      try: () => (this.#options.platform === "win32" ? this.#windowsState() : this.#macState()),
      catch: (cause) => new RemoteWorkflowError({ cause }),
    });
    return this.#snapshot();
  }).bind(this);

  readonly set = Effect.fn("RemoteDesktopLockedAccess.set")(function* (
    this: RemoteDesktopLockedAccess,
    enabled: boolean,
  ): Effect.fn.Return<LockedScreenAccessStatus, RemoteWorkflowError> {
    if (!this.#supported())
      return yield* new RemoteWorkflowError({ cause: new Error(sourceText("error.remote.lockedAccessUnsupported")) });
    if (this.#changing)
      return yield* new RemoteWorkflowError({ cause: new Error(sourceText("error.remote.lockedAccessBusy")) });
    this.#changing = true;
    yield* Effect.tryPromise({
      try: () => (enabled ? this.#install() : this.#uninstall()),
      catch: (cause) => new RemoteWorkflowError({ cause }),
    }).pipe(
      Effect.ensuring(
        Effect.sync(() => {
          this.#changing = false;
        }),
      ),
    );
    return yield* this.status();
  }).bind(this);

  async #windowsState(): Promise<LockedScreenAccessState> {
    const query = await this.#run("sc.exe", ["query", WINDOWS_LOCKED_ACCESS_SERVICE]);
    if (query.code === WINDOWS_SERVICE_MISSING || query.code !== 0) return "off";
    const sunshine = this.#options.runtimePaths?.sunshine;
    const service = this.#options.windowsServiceExecutable;
    if (!sunshine || !service) return "off";
    const [installedSunshine, bundledSunshine, installedService, bundledService] = await Promise.all([
      fileHash(join(this.#windowsLayout.runtimeDirectory, "sunshine.exe")),
      fileHash(sunshine),
      fileHash(this.#windowsLayout.serviceExecutable),
      fileHash(service),
    ]);
    if (!installedSunshine || !installedService) return "update";
    return installedSunshine === bundledSunshine && installedService === bundledService ? "on" : "update";
  }

  async #macState(): Promise<LockedScreenAccessState> {
    this.#loginWindowCredentials = await this.#readLoginWindowCredentials();
    const installedPlist = await fileHash(MAC_LOGIN_WINDOW_AGENT_PLIST);
    if (!installedPlist) return "off";
    const sunshine = this.#options.runtimePaths?.sunshine;
    if (!this.#loginWindowCredentials || !sunshine) return "update";
    const [installedSunshine, bundledSunshine] = await Promise.all([
      fileHash(MAC_LOGIN_WINDOW_SUNSHINE),
      fileHash(sunshine),
    ]);
    return installedSunshine && installedSunshine === bundledSunshine ? "on" : "update";
  }

  get #credentialsPath(): string {
    return join(this.#options.userDataDirectory, LOGIN_WINDOW_CREDENTIALS_FILE);
  }

  async #readLoginWindowCredentials(): Promise<LoginWindowCredentials | null> {
    try {
      return decodeLoginWindowCredentials(JSON.parse(await readFile(this.#credentialsPath, "utf8")));
    } catch {
      return null;
    }
  }

  async #install(): Promise<void> {
    const runtime = this.#options.runtimePaths;
    if (!runtime) throw new Error(sourceText("error.remote.lockedAccessUnsupported"));
    if (this.#options.platform === "win32") {
      const service = this.#options.windowsServiceExecutable;
      if (!service) throw new Error(sourceText("error.remote.lockedAccessUnsupported"));
      const identity = await this.#run("powershell.exe", WINDOWS_CURRENT_USER_SID_COMMAND);
      const script = windowsInstallScript({
        runtimeSource: dirname(runtime.sunshine),
        serviceSource: service,
        userSid: identity.stdout.trim(),
        layout: this.#windowsLayout,
      });
      await this.#elevated("powershell.exe", windowsElevatedCommand(script));
      return;
    }
    const credentials: LoginWindowCredentials = {
      version: 1,
      username: "codebot",
      password: randomBytes(32).toString("base64url"),
      port: MAC_LOGIN_WINDOW_SUNSHINE_PORT,
    };
    const salt = randomBytes(16).toString("hex");
    const script = macInstallScript({
      sunshineApp: dirname(dirname(dirname(runtime.sunshine))),
      credentials: {
        username: credentials.username,
        salt,
        hash: sunshinePasswordHash(credentials.password, salt),
        port: credentials.port,
      },
    });
    await writeFile(this.#credentialsPath, `${JSON.stringify(credentials)}\n`, { mode: 0o600 });
    await chmod(this.#credentialsPath, 0o600);
    try {
      await this.#elevated("/usr/bin/osascript", macElevatedCommand(script));
    } catch (error) {
      if (!(await fileHash(MAC_LOGIN_WINDOW_AGENT_PLIST))) await rm(this.#credentialsPath, { force: true });
      throw error;
    }
  }

  async #uninstall(): Promise<void> {
    if (this.#options.platform === "win32") {
      await this.#elevated("powershell.exe", windowsElevatedCommand(windowsUninstallScript(this.#windowsLayout)));
      return;
    }
    await this.#elevated("/usr/bin/osascript", macElevatedCommand(macUninstallScript()));
    await rm(this.#credentialsPath, { force: true });
  }

  async #elevated(file: string, args: string[]): Promise<void> {
    const result = await this.#run(file, args);
    if (result.code !== 0) throw new Error(sourceText("error.remote.lockedAccessChangeFailed"));
  }
}
