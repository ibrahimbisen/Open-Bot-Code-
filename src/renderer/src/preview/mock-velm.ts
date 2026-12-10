import { type CodeBotDesktopApi, velmOffStatus } from "@codebot/contracts/ipc";

const PREVIEW_OFF = "Velm does not run in the preview.";

/** Velm in the preview: off (no Rust core runs velmd here), so the Velm tab and its actions stay hidden. */
export function createMockVelm(): CodeBotDesktopApi["velm"] {
  const status = velmOffStatus("VELM_DISABLED", PREVIEW_OFF);
  const refuse = () => Promise.reject(new Error(PREVIEW_OFF));
  const ignore = () => () => undefined;
  return {
    status: async () => status,
    connectInfo: refuse,
    restart: refuse,
    listBoards: refuse,
    openBoard: refuse,
    newBoard: refuse,
    takePendingOpen: async () => null,
    flushDone: async () => ({ accepted: false }),
    saveFile: async () => ({ saved: false }),
    onChanged: ignore,
    onOpenRequested: ignore,
    onFlushRequested: ignore,
  };
}
