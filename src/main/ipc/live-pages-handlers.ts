import type { LivePageBounds, LivePageOpenInput, LivePagePlacement } from "@codebot/contracts/ipc";
import { isNumber } from "@codebot/contracts/runtime-values";
import { Effect } from "effect";
import { runCauseEffect } from "../../backend/effect-boundary";
import type { LivePagesService } from "../live-pages/live-pages-service";
import type { AuthorizeSender } from "../trusted-ipc";
import { authorizedHandler, type IpcGroupHandlers } from "./define-ipc-group";
import { isObject, requireString } from "./validation";

const MAX_PATH_LENGTH = 4096;
const MAX_COORDINATE = 100_000;

export interface LivePagesIpcDependencies {
  livePages: Pick<LivePagesService, "list" | "open" | "close" | "reload" | "place">;
  requireMainRenderer: AuthorizeSender;
}

const decodeNothing = () => undefined;

function decodeOpenInput(value: unknown): LivePageOpenInput {
  if (!isObject(value)) throw new Error("Invalid live page input.");
  return { path: requireString(value.path, "path", MAX_PATH_LENGTH) };
}

function coordinate(value: unknown): number {
  if (!isNumber(value) || !Number.isFinite(value) || Math.abs(value) > MAX_COORDINATE)
    throw new Error("Invalid live page bounds.");
  return value;
}

function decodeBounds(value: unknown): LivePageBounds | null {
  if (value === null) return null;
  if (!isObject(value)) throw new Error("Invalid live page bounds.");
  return {
    x: coordinate(value.x),
    y: coordinate(value.y),
    width: coordinate(value.width),
    height: coordinate(value.height),
  };
}

function decodePlacement(value: unknown): LivePagePlacement {
  if (!isObject(value)) throw new Error("Invalid live page placement.");
  return { bounds: decodeBounds(value.bounds) };
}

export function livePagesIpcHandlers({
  livePages,
  requireMainRenderer,
}: LivePagesIpcDependencies): Pick<IpcGroupHandlers, "livePages"> {
  return {
    livePages: {
      list: authorizedHandler(requireMainRenderer, decodeNothing, () => runCauseEffect(livePages.list())),
      open: authorizedHandler(requireMainRenderer, decodeOpenInput, (_event, { path }) =>
        Effect.runPromise(livePages.open(path)),
      ),
      close: authorizedHandler(requireMainRenderer, decodeNothing, () => Effect.runPromise(livePages.close())),
      reload: authorizedHandler(requireMainRenderer, decodeNothing, () => Effect.runPromise(livePages.reload())),
      place: authorizedHandler(requireMainRenderer, decodePlacement, (_event, { bounds }) => livePages.place(bounds)),
    },
  };
}
