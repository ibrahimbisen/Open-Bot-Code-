import { execFile } from "node:child_process";
import { existsSync } from "node:fs";

export const REMOTE_POWER_ACTIONS = ["lock", "restart"] as const;
export type RemotePowerAction = (typeof REMOTE_POWER_ACTIONS)[number];
export type RemotePowerResult = "done" | "unavailable";

export interface RemotePowerCommand {
  file: string;
  args: string[];
}

export interface RemotePowerDependencies {
  platform: "darwin" | "win32" | "linux";
  run: (command: RemotePowerCommand) => Promise<boolean>;
  exists: (path: string) => boolean;
}

const MAC_CG_SESSION = "/System/Library/CoreServices/Menu Extras/User.menu/Contents/Resources/CGSession";
const COMMAND_TIMEOUT_MS = 10_000;

export function isRemotePowerAction(value: unknown): value is RemotePowerAction {
  return value === "lock" || value === "restart";
}

export function powerCommandCandidates(
  platform: RemotePowerDependencies["platform"],
  action: RemotePowerAction,
  exists: (path: string) => boolean,
): RemotePowerCommand[] {
  if (platform === "darwin") {
    if (action === "lock")
      return [
        ...(exists(MAC_CG_SESSION) ? [{ file: MAC_CG_SESSION, args: ["-suspend"] }] : []),
        { file: "pmset", args: ["displaysleepnow"] },
      ];
    return [{ file: "osascript", args: ["-e", 'tell application "System Events" to restart'] }];
  }
  if (platform === "win32") {
    if (action === "lock") return [{ file: "rundll32.exe", args: ["user32.dll,LockWorkStation"] }];
    return [{ file: "shutdown", args: ["/r", "/t", "5"] }];
  }
  if (action === "lock")
    return [
      { file: "loginctl", args: ["lock-session"] },
      { file: "xdg-screensaver", args: ["lock"] },
    ];
  return [
    { file: "systemctl", args: ["reboot"] },
    { file: "loginctl", args: ["reboot"] },
  ];
}

export async function runRemotePowerAction(
  action: RemotePowerAction,
  dependencies: RemotePowerDependencies,
): Promise<RemotePowerResult> {
  for (const command of powerCommandCandidates(dependencies.platform, action, dependencies.exists)) {
    if (await dependencies.run(command)) return "done";
  }
  return "unavailable";
}

export function runPowerCommand(command: RemotePowerCommand): Promise<boolean> {
  return new Promise((resolve) => {
    execFile(command.file, command.args, { timeout: COMMAND_TIMEOUT_MS, windowsHide: true }, (error) =>
      resolve(error === null),
    );
  });
}

export function systemRemotePowerDependencies(platform: RemotePowerDependencies["platform"]): RemotePowerDependencies {
  return { platform, run: runPowerCommand, exists: existsSync };
}
