import type { CodeBotDesktopApi } from "@codebot/contracts/ipc";

export function livePageSharesPort(): CodeBotDesktopApi["livePageShares"] {
  return window.codebot.livePageShares;
}
