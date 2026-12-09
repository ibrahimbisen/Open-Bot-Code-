import type { IpcMainInvokeEvent } from "electron";
import type { RustVelmCalls } from "../rust-bridge";
import { authorizedHandler, eventHandler, type IpcGroupHandlers } from "./define-ipc-group";
import { requireMainRenderer } from "./main-renderer-sender";
import { parseVelmBoardRef, parseVelmFlushDone, parseVelmNewBoardInput } from "./velm-inputs";

export interface VelmIpcDependencies {
  /** Velm in this app (`rustVelmForApp`): its renderer calls, or the status that says why it is off. */
  readonly velm: RustVelmCalls;
  readonly getMainWindow: Parameters<typeof requireMainRenderer>[0];
}

/**
 * The `velm` group. Only the main frame of the main window may call it: the Velm page lives there, and
 * `connectInfo` hands out velmd's token. While Velm is off, `status` answers why, `takePendingOpen` has nothing,
 * `flushDone` is not accepted, and the other calls fail with the same reason.
 */
export function velmIpcHandlers({ velm, getMainWindow }: VelmIpcDependencies): Pick<IpcGroupHandlers, "velm"> {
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
    },
  };
}
