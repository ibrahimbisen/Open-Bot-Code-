import type { CodeBotDesktopApi } from "@codebot/contracts/ipc";

export function cloudSyncPort(): CodeBotDesktopApi["cloudSync"] {
  return window.codebot.cloudSync;
}
