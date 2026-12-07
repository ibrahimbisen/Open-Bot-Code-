import type { CodeBotDesktopApi } from "@codebot/contracts/ipc";

export interface ComputersPort {
  storage: Pick<CodeBotDesktopApi["storage"], "getMachineMetrics">;
}

export function computersPort(): ComputersPort {
  return window.codebot;
}
