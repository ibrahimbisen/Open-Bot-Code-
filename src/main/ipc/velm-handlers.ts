import type { VelmFileSaved, VelmSaveFileInput } from "@codebot/contracts/ipc";
import type { IpcMainInvokeEvent } from "electron";
import type { RustVelmCalls } from "../rust-bridge";
import { authorizedHandler, eventHandler, type IpcGroupHandlers } from "./define-ipc-group";
import { requireMainRenderer } from "./main-renderer-sender";
import { parseVelmBoardRef, parseVelmFlushDone, parseVelmNewBoardInput, parseVelmSaveFile } from "./velm-inputs";

export interface VelmIpcDependencies {
  readonly velm: RustVelmCalls;
  readonly getMainWindow: Parameters<typeof requireMainRenderer>[0];
  readonly saveFile: (input: VelmSaveFileInput) => Promise<VelmFileSaved>;
}

export function velmIpcHandlers({
  velm,
  getMainWindow,
  saveFile,
}: VelmIpcDependencies): Pick<IpcGroupHandlers, "velm"> {
  const fromMainWindow = requireMainRenderer(getMainWindow);
  const running = () => {
    if (velm.api) return velm.api;
    throw new Error(velm.offStatus.state === "disabled" ? velm.offStatus.message : "Velm is off.");
  };
  const query =
    <Result>(run: () => Result) =>
    (event: IpcMainInvokeEvent) => {
      fromMainWindow(event);
      return run();
    };
  return {
    velm: {
      status: eventHandler(query(() => (velm.api ? velm.api.status() : velm.offStatus))),
      connectInfo: eventHandler(query(() => running().connectInfo())),
      restart: eventHandler(query(() => running().restart())),
      listBoards: eventHandler(query(() => running().listBoards())),
      openBoard: authorizedHandler(fromMainWindow, parseVelmBoardRef, (_event, { id }) => running().openBoard(id)),
      newBoard: authorizedHandler(fromMainWindow, parseVelmNewBoardInput, (_event, input) =>
        running().newBoard(input?.title),
      ),
      takePendingOpen: eventHandler(query(() => (velm.api ? velm.api.takePendingOpen() : null))),
      flushDone: authorizedHandler(fromMainWindow, parseVelmFlushDone, (_event, { id, unsaved }) =>
        velm.api ? velm.api.flushDone(id, unsaved) : { accepted: false },
      ),
      saveFile: authorizedHandler(fromMainWindow, parseVelmSaveFile, (_event, input) => saveFile(input)),
    },
  };
}
