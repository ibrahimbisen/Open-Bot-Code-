import type {
  LivePageBounds,
  LivePageOpenInput,
  LivePagePlacement,
  LivePagePreviewInput,
} from "@codebot/contracts/ipc";
import { isNumber, isString } from "@codebot/contracts/runtime-values";
import { Effect } from "effect";
import { runCauseEffect } from "../../backend/effect-boundary";
import type { LivePagePreviews } from "../live-pages/live-page-previews";
import type { LivePagesService } from "../live-pages/live-pages-service";
import type { AuthorizeSender } from "../trusted-ipc";
import { authorizedHandler, type IpcGroupHandlers } from "./define-ipc-group";
import { isObject, requireString } from "./validation";

const MAX_PATH_LENGTH = 4096;
const MAX_FILE_ID_LENGTH = 200;
const MAX_VERSION_LENGTH = 1024;
const MAX_COORDINATE = 100_000;

export interface LivePagesIpcDependencies {
  livePages: Pick<LivePagesService, "list" | "open" | "close" | "reload" | "place">;
  previews: Pick<LivePagePreviews, "preview" | "listed">;
  requireMainRenderer: AuthorizeSender;
}

const decodeNothing = () => undefined;

function decodeOpenInput(value: unknown): LivePageOpenInput {
  if (!isObject(value)) throw new Error("Invalid live page input.");
  return { path: requireString(value.path, "path", MAX_PATH_LENGTH) };
}

function decodePreviewInput(value: unknown): LivePagePreviewInput {
  if (!isObject(value) || !isString(value.fileId) || value.fileId.length > MAX_FILE_ID_LENGTH)
    throw new Error("Invalid live page preview input.");
  return {
    path: requireString(value.path, "path", MAX_PATH_LENGTH),
    fileId: value.fileId,
    version: requireString(value.version, "version", MAX_VERSION_LENGTH),
  };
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
  previews,
  requireMainRenderer,
}: LivePagesIpcDependencies): Pick<IpcGroupHandlers, "livePages"> {
  return {
    livePages: {
      list: authorizedHandler(requireMainRenderer, decodeNothing, () =>
        runCauseEffect(livePages.list().pipe(Effect.tap((list) => Effect.sync(() => previews.listed(list))))),
      ),
      preview: authorizedHandler(requireMainRenderer, decodePreviewInput, (_event, input) =>
        Effect.runPromise(previews.preview(input)),
      ),
      open: authorizedHandler(requireMainRenderer, decodeOpenInput, (_event, { path }) =>
        Effect.runPromise(livePages.open(path)),
      ),
      close: authorizedHandler(requireMainRenderer, decodeNothing, () => Effect.runPromise(livePages.close())),
      reload: authorizedHandler(requireMainRenderer, decodeNothing, () => Effect.runPromise(livePages.reload())),
      place: authorizedHandler(requireMainRenderer, decodePlacement, (_event, { bounds }) => livePages.place(bounds)),
    },
  };
}
