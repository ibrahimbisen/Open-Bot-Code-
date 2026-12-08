import type { CodeBotDesktopApi } from "@codebot/contracts/ipc";

export interface LivePagesPort {
  livePages: CodeBotDesktopApi["livePages"];
  cloudSync: Pick<CodeBotDesktopApi["cloudSync"], "status" | "onChanged">;
}

export function livePagesPort(): LivePagesPort {
  return window.codebot;
}
