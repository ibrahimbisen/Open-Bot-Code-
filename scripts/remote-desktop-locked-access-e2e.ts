import assert from "node:assert/strict";
import { type ChildProcess, execFileSync, spawnSync } from "node:child_process";
import { existsSync, readdirSync, statSync } from "node:fs";
import { chmod, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { sourceText } from "@codebot/i18n/source";
import { createCodeBotLogger } from "@codebot/logging";
import { Effect } from "effect";
import { runCauseEffect } from "../src/backend/effect-boundary";
import { RemoteDesktopLockedAccess } from "../src/main/remote-desktop-locked-access";
import {
  MAC_LOGIN_WINDOW_AGENT_PLIST,
  MAC_LOGIN_WINDOW_HELPER_DIRECTORY,
  MAC_LOGIN_WINDOW_STATE_DIRECTORY,
  MAC_LOGIN_WINDOW_SUNSHINE,
  macInstallScript,
  macUninstallScript,
  WINDOWS_CURRENT_USER_SID_COMMAND,
  WINDOWS_LOCKED_ACCESS_SERVICE,
  windowsInstallScript,
  windowsLockedAccessLayout,
  windowsUninstallScript,
} from "../src/main/remote-desktop-locked-access-scripts";
import type { RemoteDesktopRuntimePaths } from "../src/main/remote-desktop-runtime-artifact";
import { RemoteScreenGateway, type RemoteScreenLockedAccess } from "../src/main/remote-screen-gateway";
import { sunshinePasswordHash } from "../src/main/sunshine-moonlight-runtime";
import { buildRemoteDesktopService } from "./build-remote-desktop-service";

const logger = createCodeBotLogger("remote-desktop-locked-access-e2e");
const ROOT = resolve(import.meta.dirname, "..");
const OUT = resolve(ROOT, ".codebot-build/remote-desktop-locked-access-e2e");
const DISPLAY = { id: "1", label: "Primary display", width: 1920, height: 1080, primary: true };
const checks: Array<{ name: string; ok: boolean; detail?: string }> = [];

function check(name: string, ok: boolean, detail?: string): void {
  checks.push({ name, ok, ...(detail === undefined ? {} : { detail }) });
  logger.info(`${ok ? "PASS" : "FAIL"} ${name}${detail ? `: ${detail}` : ""}`);
}

function run(file: string, args: string[]): string {
  return execFileSync(file, args, { encoding: "utf8", windowsHide: true });
}

function tryRun(file: string, args: string[]): { code: number; output: string } {
  const result = spawnSync(file, args, { encoding: "utf8", windowsHide: true });
  return { code: result.status ?? 1, output: `${result.stdout ?? ""}${result.stderr ?? ""}` };
}

async function waitFor(condition: () => boolean | Promise<boolean>, timeoutMs: number): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await condition()) return true;
    await new Promise((done) => setTimeout(done, 200));
  }
  return condition();
}

function collect(child: ChildProcess): { text: () => string } {
  let text = "";
  child.stdout?.on("data", (chunk: Buffer) => {
    text += chunk.toString("utf8");
  });
  child.stderr?.on("data", (chunk: Buffer) => {
    text += chunk.toString("utf8");
  });
  return { text: () => text };
}

async function gatewayChecks(): Promise<void> {
  const state = await mkdtemp(join(tmpdir(), "codebot-locked-gateway-"));
  const paths: RemoteDesktopRuntimePaths = {
    sunshine: "/nonexistent/sunshine",
    moonlightWebServer: "/nonexistent/web-server",
    moonlightStreamer: "/nonexistent/streamer",
  };
  for (const platform of ["darwin", "win32"] as const) {
    for (const allowed of [false, true]) {
      const marker = () => {
        throw new Error("not started in this check");
      };
      let receivedSpawn: unknown = null;
      let receivedPassword: string | null = null;
      const lockedAccess: RemoteScreenLockedAccess = {
        active: () => allowed,
        allowsLockedScreen: () => allowed,
        runtimeOptions: () =>
          allowed ? { spawnProcess: marker, credentials: { username: "codebot", password: "login-window" } } : null,
      };
      const gateway = new RemoteScreenGateway({
        platform,
        unattended: false,
        lockedAccess,
        runtimePaths: paths,
        runtimeStateDirectory: state,
        getRuntimeCredentials: () => Effect.succeed({ username: "codebot", password: "user-session" }),
        getDisplays: () => [DISPLAY],
        getIceServers: () => Effect.succeed([]),
        screenLocked: () => true,
        sessionDisconnected: () => true,
        createRuntime: (options) => {
          receivedSpawn = options.spawnProcess;
          receivedPassword = options.credentials.password;
          return {
            start: () =>
              Effect.succeed({
                authHeader: "x-codebot-e2e",
                baseUrl: "http://127.0.0.1:9",
                hostId: 1,
                hostIds: [1, 2, 3, 4],
                desktopAppId: 1,
                displays: [DISPLAY],
                selectedDisplayId: DISPLAY.id,
              }),
            selectDisplay: () => Effect.void,
            stop: () => Effect.void,
          };
        },
      });
      check(`${platform}: capabilities say unattended=${allowed}`, gateway.capabilities().unattended === allowed);
      const result = await runCauseEffect(
        Effect.result(
          gateway.createSession({
            serverId: "locked-e2e",
            memberId: "owner",
            teamSessionId: `locked-${platform}-${allowed}`,
            teamSessionExpiresAt: new Date(Date.now() + 600_000).toISOString(),
            publicHttpBaseUrl: "http://127.0.0.1:9",
          }),
        ),
      );
      const expectedRefusal = sourceText(
        platform === "darwin" ? "error.remote.macScreenLocked" : "error.remote.windowsSessionDisconnected",
      );
      if (allowed) {
        check(`${platform}: a locked computer accepts a session when locked access is on`, result._tag === "Success");
        check(`${platform}: the runtime uses the locked-access launcher`, receivedSpawn === marker);
        check(`${platform}: the runtime uses the locked-access credentials`, receivedPassword === "login-window");
      } else {
        const message = result._tag === "Failure" ? String(result.failure.cause) : "";
        check(
          `${platform}: a locked computer refuses a session when locked access is off`,
          result._tag === "Failure" && message.includes(expectedRefusal),
          message,
        );
      }
      await runCauseEffect(gateway.stop());
    }
  }
  await rm(state, { recursive: true, force: true });
}

const FAKE_SUNSHINE = `using System;
using System.IO;
using System.Security.Principal;
using System.Threading;
internal static class FakeSunshine {
  private static int Main(string[] args) {
    var config = File.ReadAllLines(args[0]);
    string certificate = null;
    foreach (var line in config) {
      Console.WriteLine("conf " + line);
      if (line.StartsWith("cert = ")) certificate = line.Substring(7);
    }
    File.WriteAllText(certificate, "-----BEGIN CERTIFICATE-----\\nfake\\n-----END CERTIFICATE-----\\n");
    Console.WriteLine("fake-sunshine user=" + WindowsIdentity.GetCurrent().Name + " session=" + System.Diagnostics.Process.GetCurrentProcess().SessionId + " setup=" + Environment.GetEnvironmentVariable("CODEBOT_REMOTE_SETUP"));
    Console.Out.Flush();
    Thread.Sleep(Timeout.Infinite);
    return 0;
  }
}
`;

function compileFakeSunshine(directory: string): void {
  const windows = process.env.SystemRoot ?? "C:\\Windows";
  const csc = join(windows, "Microsoft.NET", "Framework64", "v4.0.30319", "csc.exe");
  const source = join(directory, "FakeSunshine.cs");
  execFileSync(
    csc,
    ["/nologo", "/target:exe", "/platform:x64", `/out:${join(directory, "runtime", "sunshine.exe")}`, source],
    {
      stdio: "inherit",
    },
  );
}

async function windowsChecks(): Promise<void> {
  const work = await mkdtemp(join(tmpdir(), "codebot-locked-windows-"));
  await mkdir(join(work, "runtime"), { recursive: true });
  await writeFile(join(work, "FakeSunshine.cs"), FAKE_SUNSHINE);
  compileFakeSunshine(work);
  const service = await buildRemoteDesktopService(ROOT);
  const layout = windowsLockedAccessLayout(process.env);
  const userSid = run("powershell.exe", WINDOWS_CURRENT_USER_SID_COMMAND).trim();
  const runtimePaths: RemoteDesktopRuntimePaths = {
    sunshine: join(work, "runtime", "sunshine.exe"),
    moonlightWebServer: join(work, "runtime", "web-server.exe"),
    moonlightStreamer: join(work, "runtime", "streamer.exe"),
  };
  const access = new RemoteDesktopLockedAccess({
    platform: "win32",
    runtimePaths,
    windowsServiceExecutable: service,
    userDataDirectory: work,
  });
  check("win32: status is off before the install", (await runCauseEffect(access.status())).state === "off");
  const install = windowsInstallScript({
    runtimeSource: join(work, "runtime"),
    serviceSource: service,
    userSid,
    layout,
  });
  await writeFile(join(work, "install.ps1"), install);
  run("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(work, "install.ps1")]);
  const configuration = run("sc.exe", ["qc", WINDOWS_LOCKED_ACCESS_SERVICE]);
  check(
    "win32: the service runs as LocalSystem",
    /SERVICE_START_NAME\s*:\s*LocalSystem/u.test(configuration),
    configuration,
  );
  check("win32: the service starts only on demand", /START_TYPE\s*:\s*3\s+DEMAND_START/u.test(configuration));
  check("win32: the service path is quoted", configuration.includes(`"${layout.serviceExecutable}"`), configuration);
  const security = run("sc.exe", ["sdshow", WINDOWS_LOCKED_ACCESS_SERVICE]);
  const userAce = new RegExp(`\\(A;;[A-Z]*RPWP[A-Z]*;;;(?:${userSid}${userSid.endsWith("-500") ? "|LA" : ""})\\)`, "u");
  check("win32: the signed-in user may start and stop the service", userAce.test(security), security.trim());
  const owner = run("powershell.exe", [
    "-NoProfile",
    "-Command",
    `(Get-Acl -LiteralPath '${layout.stateDirectory}').Owner`,
  ]).trim();
  check("win32: the state folder belongs to SYSTEM", owner === "NT AUTHORITY\\SYSTEM", owner);
  check("win32: status is on after the install", (await runCauseEffect(access.status())).state === "on");

  const userState = join(work, "user-state");
  await mkdir(userState, { recursive: true });
  const salt = "00112233445566778899aabbccddeeff";
  await writeFile(
    join(userState, "sunshine-credentials.json"),
    JSON.stringify({ username: "codebot", salt, password: sunshinePasswordHash("e2e", salt) }),
  );
  const conf = join(userState, "sunshine.conf");
  await writeFile(
    conf,
    [
      "port = 47989",
      "output_name = \\\\.\\DISPLAY1",
      `credentials_file = ${join(userState, "sunshine-credentials.json")}`,
      `cert = ${join(userState, "sunshine-cert.pem")}`,
      "log_path = C:\\Windows\\codebot-should-not-exist.log",
      "",
    ].join("\n"),
  );
  const options = access.runtimeOptions();
  assert(options, "The locked access gave no runtime options.");
  const bridge = options.spawnProcess(runtimePaths.sunshine, [conf], {
    cwd: work,
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: true,
  });
  const output = collect(bridge);
  const started = await waitFor(() => output.text().includes("fake-sunshine user="), 60_000);
  const line = output.text().match(/fake-sunshine user=([^\r\n]*)/u)?.[0] ?? "";
  check("win32: the bridge started Sunshine through the service", started, output.text().slice(-2_000));
  check("win32: Sunshine runs as SYSTEM", /user=NT AUTHORITY\\SYSTEM/iu.test(line), line);
  check("win32: Sunshine runs in the console session, not session 0", /session=[1-9]\d*/u.test(line), line);
  check("win32: Sunshine gets the setup environment", line.includes("setup=1"), line);
  const serviceConf = await readFile(join(layout.stateDirectory, "sunshine.conf"), "utf8");
  check(
    "win32: the service keeps the port and display",
    /port = 47989/u.test(serviceConf) && serviceConf.includes("DISPLAY1"),
  );
  check(
    "win32: the service ignores file paths from the user",
    !serviceConf.includes("codebot-should-not-exist") && serviceConf.includes(layout.stateDirectory),
  );
  check(
    "win32: the bridge copied the Sunshine certificate",
    await waitFor(() => existsSync(join(userState, "sunshine-cert.pem")), 10_000),
  );
  bridge.kill();
  const stopped = await waitFor(
    () => /STATE\s*:\s*1\s+STOPPED/u.test(tryRun("sc.exe", ["query", WINDOWS_LOCKED_ACCESS_SERVICE]).output),
    30_000,
  );
  check("win32: the service stops when the app side ends", stopped);
  const fakeLeft = tryRun("tasklist.exe", ["/FI", "IMAGENAME eq sunshine.exe", "/NH"]).output;
  check("win32: Sunshine stops with the service", !/sunshine\.exe/iu.test(fakeLeft), fakeLeft.trim());

  const refused = tryRun("sc.exe", [
    "start",
    WINDOWS_LOCKED_ACCESS_SERVICE,
    "--user",
    "codebot",
    "--salt",
    salt,
    "--hash",
    sunshinePasswordHash("e2e", salt),
    "--owner",
    String(process.pid),
    "--set",
    "port=47989",
    "--set",
    "log_path=C:\\Windows\\evil.log",
  ]);
  await waitFor(() => /STOPPED/u.test(tryRun("sc.exe", ["query", WINDOWS_LOCKED_ACCESS_SERVICE]).output), 20_000);
  check(
    "win32: the service refuses a setting that is not allowed",
    !existsSync("C:\\Windows\\evil.log") &&
      /STOPPED/u.test(tryRun("sc.exe", ["query", WINDOWS_LOCKED_ACCESS_SERVICE]).output),
    refused.output.trim(),
  );

  await writeFile(join(work, "uninstall.ps1"), windowsUninstallScript(layout));
  run("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(work, "uninstall.ps1")]);
  check(
    "win32: the uninstall removes the service",
    tryRun("sc.exe", ["query", WINDOWS_LOCKED_ACCESS_SERVICE]).code !== 0,
  );
  check(
    "win32: the uninstall removes the files",
    !existsSync(layout.installDirectory) && !existsSync(layout.stateDirectory),
  );
  check("win32: status is off after the uninstall", (await runCauseEffect(access.status())).state === "off");

  run("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(work, "install.ps1")]);
  check("win32: the service is installed again", (await runCauseEffect(access.status())).state === "on");
  run("powershell.exe", [
    "-NoProfile",
    "-Command",
    `Start-Process -FilePath '${layout.serviceExecutable}' -ArgumentList 'uninstall' -Verb RunAs -Wait`,
  ]);
  await expectWindowsServiceRemoved("the service program's uninstall command", layout);
  await rm(work, { recursive: true, force: true });
}

async function expectWindowsServiceRemoved(
  remover: string,
  layout: ReturnType<typeof windowsLockedAccessLayout>,
): Promise<void> {
  check(
    `win32: ${remover} removes the service`,
    await waitFor(() => tryRun("sc.exe", ["query", WINDOWS_LOCKED_ACCESS_SERVICE]).code !== 0, 60_000),
  );
  check(
    `win32: ${remover} removes the files`,
    await waitFor(() => !existsSync(layout.installDirectory) && !existsSync(layout.stateDirectory), 30_000),
  );
}

function findFile(directory: string, name: string, depth: number): string | null {
  if (!existsSync(directory)) return null;
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isFile() && entry.name === name) return path;
    if (entry.isDirectory() && depth > 0) {
      const found = findFile(path, name, depth - 1);
      if (found) return found;
    }
  }
  return null;
}

async function windowsInstallerChecks(installer: string): Promise<void> {
  const work = await mkdtemp(join(tmpdir(), "codebot-locked-installer-"));
  await mkdir(join(work, "runtime"), { recursive: true });
  await writeFile(join(work, "FakeSunshine.cs"), FAKE_SUNSHINE);
  compileFakeSunshine(work);
  run("powershell.exe", ["-NoProfile", "-Command", `Start-Process -FilePath '${installer}' -ArgumentList '/S' -Wait`]);
  const programs = join(process.env.LOCALAPPDATA ?? "", "Programs");
  const uninstaller = findFile(programs, "Uninstall OpenBot Code.exe", 2);
  check("win32 installer: the app is installed", uninstaller !== null, programs);
  assert(uninstaller, "The installer did not install the app.");
  const service = join(
    dirname(uninstaller),
    "resources",
    "remote-desktop-service",
    "win32",
    "x64",
    "codebot-remote-desktop-service.exe",
  );
  check("win32 installer: the app contains the service program", existsSync(service), service);
  const layout = windowsLockedAccessLayout(process.env);
  const userSid = run("powershell.exe", WINDOWS_CURRENT_USER_SID_COMMAND).trim();
  await writeFile(
    join(work, "install.ps1"),
    windowsInstallScript({ runtimeSource: join(work, "runtime"), serviceSource: service, userSid, layout }),
  );
  run("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(work, "install.ps1")]);
  check(
    "win32 installer: the service is installed from the app",
    tryRun("sc.exe", ["query", WINDOWS_LOCKED_ACCESS_SERVICE]).code === 0 && existsSync(layout.serviceExecutable),
  );
  run("powershell.exe", [
    "-NoProfile",
    "-Command",
    `Start-Process -FilePath '${uninstaller}' -ArgumentList '/S' -Wait`,
  ]);
  check("win32 installer: the uninstaller removes the app", await waitFor(() => !existsSync(uninstaller), 120_000));
  await expectWindowsServiceRemoved("the app uninstaller", layout);
  await rm(work, { recursive: true, force: true });
}

async function macChecks(): Promise<void> {
  const work = await mkdtemp(join(tmpdir(), "codebot-locked-mac-"));
  const app = join(work, "runtime", "Sunshine.app");
  const executable = join(app, "Contents", "MacOS", "Sunshine");
  await mkdir(join(app, "Contents", "MacOS"), { recursive: true });
  await writeFile(executable, "#!/bin/sh\necho fake-sunshine\nsleep 600\n");
  await chmod(executable, 0o755);
  const runtimePaths: RemoteDesktopRuntimePaths = {
    sunshine: executable,
    moonlightWebServer: join(work, "runtime", "web-server"),
    moonlightStreamer: join(work, "runtime", "streamer"),
  };
  let atLoginWindow = false;
  const access = new RemoteDesktopLockedAccess({
    platform: "darwin",
    runtimePaths,
    windowsServiceExecutable: null,
    userDataDirectory: work,
    consoleAtLoginWindow: () => atLoginWindow,
  });
  check("darwin: status is off before the install", (await runCauseEffect(access.status())).state === "off");
  const password = "codebot-e2e-login-window";
  const salt = "00112233445566778899aabbccddeeff";
  await writeFile(
    join(work, "remote-desktop-login-window.json"),
    JSON.stringify({ version: 1, username: "codebot", password, port: 48_300 }),
  );
  const install = macInstallScript({
    sunshineApp: app,
    credentials: { username: "codebot", salt, hash: sunshinePasswordHash(password, salt), port: 48_300 },
  });
  await writeFile(join(work, "install.sh"), install);
  run("sudo", ["/bin/sh", join(work, "install.sh")]);
  const plist = statSync(MAC_LOGIN_WINDOW_AGENT_PLIST);
  check("darwin: the agent belongs to root", plist.uid === 0 && plist.gid === 0);
  check("darwin: the agent is not writable by others", (plist.mode & 0o777) === 0o644);
  const sessionTypes = run("/usr/bin/plutil", [
    "-extract",
    "LimitLoadToSessionType",
    "json",
    "-o",
    "-",
    MAC_LOGIN_WINDOW_AGENT_PLIST,
  ]).trim();
  check("darwin: the agent loads only at the login window", sessionTypes === '["LoginWindow"]', sessionTypes);
  const program = run("/usr/bin/plutil", [
    "-extract",
    "ProgramArguments.0",
    "raw",
    "-o",
    "-",
    MAC_LOGIN_WINDOW_AGENT_PLIST,
  ]).trim();
  check("darwin: the agent runs the root-owned Sunshine copy", program === MAC_LOGIN_WINDOW_SUNSHINE, program);
  check("darwin: the Sunshine copy belongs to root", statSync(MAC_LOGIN_WINDOW_SUNSHINE).uid === 0);
  check(
    "darwin: the helper folder is not writable by others",
    (statSync(MAC_LOGIN_WINDOW_HELPER_DIRECTORY).mode & 0o022) === 0,
  );
  const credentialsMode = statSync(join(MAC_LOGIN_WINDOW_STATE_DIRECTORY, "sunshine-credentials.json")).mode & 0o777;
  check("darwin: only root reads the credentials", credentialsMode === 0o600);
  const certificate = tryRun("/usr/bin/openssl", [
    "x509",
    "-noout",
    "-subject",
    "-in",
    join(MAC_LOGIN_WINDOW_STATE_DIRECTORY, "sunshine-cert.pem"),
  ]);
  check("darwin: the install made a certificate", certificate.code === 0, certificate.output.trim());
  const loaded = tryRun("/bin/launchctl", [
    "print",
    `gui/${process.getuid?.() ?? 501}/app.openbotcode.remote-desktop.loginwindow`,
  ]);
  check("darwin: the agent does not load in the signed-in session", loaded.code !== 0);
  check("darwin: status is on after the install", (await runCauseEffect(access.status())).state === "on");
  check("darwin: a signed-in console gives no login window runtime", access.runtimeOptions() === null);
  atLoginWindow = true;
  const options = access.runtimeOptions();
  check(
    "darwin: the login window runtime uses the saved port and credentials",
    options?.credentials?.password === password &&
      (options.allocateSunshineBasePort ? await Effect.runPromise(options.allocateSunshineBasePort()) : 0) === 48_300,
  );
  const userState = join(work, "user-state");
  await mkdir(userState, { recursive: true });
  assert(options, "The locked access gave no runtime options.");
  const bridge = options.spawnProcess(executable, [join(userState, "sunshine.conf")], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  const exited = await new Promise<number | null>((done) => bridge.once("exit", (code) => done(code)));
  check(
    "darwin: the bridge copies the certificate and ends when the console is not at the login window",
    existsSync(join(userState, "sunshine-cert.pem")) && exited === 1,
    `exit ${exited}`,
  );
  await writeFile(join(work, "uninstall.sh"), macUninstallScript());
  run("sudo", ["/bin/sh", join(work, "uninstall.sh")]);
  await rm(join(work, "remote-desktop-login-window.json"), { force: true });
  check(
    "darwin: the uninstall removes the agent and files",
    !existsSync(MAC_LOGIN_WINDOW_AGENT_PLIST) &&
      !existsSync(MAC_LOGIN_WINDOW_HELPER_DIRECTORY) &&
      !existsSync(MAC_LOGIN_WINDOW_STATE_DIRECTORY),
  );
  check("darwin: status is off after the uninstall", (await runCauseEffect(access.status())).state === "off");
  await rm(work, { recursive: true, force: true });
}

await mkdir(OUT, { recursive: true });
let failure: unknown = null;
try {
  await gatewayChecks();
  const installer = process.argv.find((argument) => argument.startsWith("--installer="))?.slice(12);
  if (process.platform === "win32" && installer) await windowsInstallerChecks(resolve(installer));
  else if (process.platform === "win32") await windowsChecks();
  else if (process.platform === "darwin" && process.env.CI === "true") await macChecks();
  else check("system install checks skipped: they run only in CI on Windows or macOS", true);
} catch (error) {
  failure = error;
  check("the test ran to the end", false, error instanceof Error ? (error.stack ?? error.message) : String(error));
}
await writeFile(
  join(OUT, "report.json"),
  `${JSON.stringify({ platform: process.platform, finishedAt: new Date().toISOString(), checks }, null, 2)}\n`,
);
const failed = checks.filter((entry) => !entry.ok);
logger.info(`${checks.length - failed.length}/${checks.length} checks passed.`);
if (failed.length > 0 || failure) process.exit(1);
