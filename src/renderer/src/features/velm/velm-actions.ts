import { useText } from "@codebot/ui/text";
import { onSettled, untrack } from "solid-js";
import { actionToast } from "../../action-toast";
import { usePlatform } from "../../platform";
import { useWindowPage } from "../window/window-page-context";
import type { VelmBoard } from "./velm-embed-protocol";
import { type VelmHost, type VelmHostStatus, type VelmPort, velmPort } from "./velm-port";
import { listenToVelmHost, requestVelmBoard, velmHostStatus } from "./velm-requests";

type VelmActionFailure = "velm.openBoardFailed" | "velm.newBoardFailed";

type VelmPlatformView = Pick<ReturnType<typeof usePlatform>, "appInfo" | "chatWindow" | "landingPreview">;

interface VelmActionSeams {
  readonly port?: VelmPort;
  readonly platform?: VelmPlatformView;
  readonly openVelm?: (source: HTMLElement | null) => void;
  readonly fail?: (failure: VelmActionFailure, error: unknown) => void;
}

interface VelmActions {
  readonly available: () => boolean;
  readonly open: (source: HTMLElement | null) => void;
  readonly openBoard: (id: string, source?: HTMLElement | null) => Promise<VelmBoard | null>;
  readonly newBoard: (title?: string, source?: HTMLElement | null) => Promise<VelmBoard | null>;
}

function mainWindow(platform: VelmPlatformView): boolean {
  return platform.chatWindow === null && !platform.landingPreview;
}

function platformShowsVelm(platform: VelmPlatformView): boolean {
  const info = platform.appInfo();
  return info !== null && info.platform !== "linux" && mainWindow(platform);
}

function hostShowsVelm(status: VelmHostStatus | null): boolean {
  return status !== null && status.state !== "disabled";
}

function velmShown(host: VelmHost | null, platform: VelmPlatformView): boolean {
  return host !== null && platformShowsVelm(platform) && hostShowsVelm(velmHostStatus());
}

export function velmAvailableOn(platform: VelmPlatformView): boolean {
  return platformShowsVelm(platform) && hostShowsVelm(velmHostStatus());
}

function useFailureToast(): (failure: VelmActionFailure, error: unknown) => void {
  const { t, errorMessage } = useText();
  return (failure, error) => {
    const title = t(failure);
    const detail = errorMessage(error, title);
    actionToast.error(title, detail === title ? undefined : { description: detail });
  };
}

export function useVelmActions(seams: VelmActionSeams = {}): VelmActions {
  const port = seams.port ?? velmPort();
  const platform = seams.platform ?? usePlatform();
  const openVelm = seams.openVelm ?? useWindowPage().openVelm;
  const fail = seams.fail ?? useFailureToast();
  const host = port.host;
  const available = () => velmShown(host, platform);

  const run = async (
    call: (velm: VelmHost) => Promise<VelmBoard>,
    failure: VelmActionFailure,
    source: HTMLElement | null,
  ): Promise<VelmBoard | null> => {
    if (!host || !untrack(available)) return null;
    try {
      const board = await call(host);
      requestVelmBoard(board.id);
      openVelm(source);
      return board;
    } catch (error) {
      fail(failure, error);
      return null;
    }
  };

  return {
    available,
    open: (source) => {
      if (untrack(available)) openVelm(source);
    },
    openBoard: (id, source = null) => run((velm) => velm.openBoard(id), "velm.openBoardFailed", source),
    newBoard: (title, source = null) => run((velm) => velm.newBoard(title ?? null), "velm.newBoardFailed", source),
  };
}

export function useVelmHostEvents(port: VelmPort = velmPort()): void {
  const platform = usePlatform();
  const windowPage = useWindowPage();
  const host = port.host;
  onSettled(() => {
    if (!host || !mainWindow(platform)) return;
    return listenToVelmHost(host, (id) => {
      const known = untrack(platform.appInfo);
      if (!hostShowsVelm(untrack(velmHostStatus)) || known?.platform === "linux") return;
      requestVelmBoard(id);
      windowPage.openVelm(null);
    });
  });
}
