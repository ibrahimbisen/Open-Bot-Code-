import type { HiddenReloadAnswer } from "@codebot/contracts/ipc";
import type { IpcMainInvokeEvent, WebContents } from "electron";
import { parseHiddenReloadAnswer } from "./app-inputs";
import { authorizedHandler, type IpcGroupHandlers } from "./define-ipc-group";

export interface HiddenReloadIpcDependencies {
  isMainWindow: (sender: WebContents) => boolean;
  answer: (answer: HiddenReloadAnswer) => void;
}

export function hiddenReloadIpcHandlers({
  isMainWindow,
  answer,
}: HiddenReloadIpcDependencies): Pick<IpcGroupHandlers, "hiddenReload"> {
  const fromMainWindow = (event: IpcMainInvokeEvent) => {
    if (!isMainWindow(event.sender)) throw new Error("Rejected hidden reload IPC request outside the main window.");
  };
  return {
    hiddenReload: {
      answer: authorizedHandler(fromMainWindow, parseHiddenReloadAnswer, (_event, reply) => answer(reply)),
    },
  };
}
