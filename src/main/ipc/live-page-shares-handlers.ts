import { runCauseEffect } from "../../backend/effect-boundary";
import type { LivePageShares } from "../live-pages/live-page-shares";
import {
  parseLivePagePeopleInput,
  parseLivePageShareAddInput,
  parseLivePageShareChangeInput,
  parseLivePageShareRemoveInput,
  parseLivePageSharesInput,
} from "../live-pages/live-page-shares-inputs";
import type { AuthorizeSender } from "../trusted-ipc";
import { authorizedHandler, type IpcGroupHandlers } from "./define-ipc-group";

export interface LivePageSharesIpcDependencies {
  livePageShares: Pick<LivePageShares, "list" | "people" | "add" | "change" | "remove">;
  fromMainRenderer: AuthorizeSender;
}

export function livePageSharesIpcHandlers({
  livePageShares,
  fromMainRenderer,
}: LivePageSharesIpcDependencies): Pick<IpcGroupHandlers, "livePageShares"> {
  return {
    livePageShares: {
      list: authorizedHandler(fromMainRenderer, parseLivePageSharesInput, (_event, input) =>
        runCauseEffect(livePageShares.list(input)),
      ),
      people: authorizedHandler(fromMainRenderer, parseLivePagePeopleInput, (_event, input) =>
        runCauseEffect(livePageShares.people(input)),
      ),
      add: authorizedHandler(fromMainRenderer, parseLivePageShareAddInput, (_event, input) =>
        runCauseEffect(livePageShares.add(input)),
      ),
      change: authorizedHandler(fromMainRenderer, parseLivePageShareChangeInput, (_event, input) =>
        runCauseEffect(livePageShares.change(input)),
      ),
      remove: authorizedHandler(fromMainRenderer, parseLivePageShareRemoveInput, (_event, input) =>
        runCauseEffect(livePageShares.remove(input)),
      ),
    },
  };
}
