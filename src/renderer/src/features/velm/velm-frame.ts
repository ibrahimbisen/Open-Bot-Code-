import {
  isVelmFrameEvent,
  readVelmFrameMessage,
  type VelmBoard,
  type VelmConnection,
  type VelmFileToSave,
  type VelmFrameErrorCode,
  type VelmHostCommand,
  type VelmHostMessage,
  type VelmSaveOutcome,
  type VelmSettingKey,
  type VelmSettings,
  type VelmTheme,
  velmEndPresentationMessage,
  velmFileSavedMessage,
  velmFlushMessage,
  velmGetSettingsMessage,
  velmInitMessage,
  velmOpenBoardMessage,
  velmRunCommandMessage,
  velmSetSettingMessage,
  velmThemeMessage,
  velmVisibilityMessage,
} from "./velm-embed-protocol";

const VELM_FLUSH_LIMIT_MS = 6_000;

export interface VelmFrameError {
  readonly code: VelmFrameErrorCode;
  readonly message: string | null;
  readonly fatal: boolean;
}

export interface VelmFrameListener {
  readonly hello: (supported: boolean) => void;
  readonly ready: () => void;
  readonly state: (board: VelmBoard | null, unsaved: boolean) => void;
  readonly error: (error: VelmFrameError) => void;
  readonly openLink: (url: string) => void;
  readonly presentation: (active: boolean) => void;
  readonly settings?: (settings: VelmSettings) => void;
  readonly openSettings?: () => void;
  readonly saveFile?: (file: VelmFileToSave | null) => Promise<VelmSaveOutcome>;
}

export interface VelmFrameBridge {
  readonly init: (connection: VelmConnection, theme: VelmTheme) => boolean;
  readonly setTheme: (theme: VelmTheme) => boolean;
  readonly openBoard: (id: string) => boolean;
  readonly setVisible: (visible: boolean) => boolean;
  readonly endPresentation: () => boolean;
  readonly getSettings: () => boolean;
  readonly setSetting: (key: VelmSettingKey, value: boolean) => boolean;
  readonly runCommand: (id: VelmHostCommand) => boolean;
  readonly flush: (limitMs?: number) => Promise<boolean>;
  readonly stop: () => void;
}

type MessageTarget = Pick<Window, "addEventListener" | "removeEventListener">;

let flushCount = 0;

function nextFlushId(): string {
  flushCount += 1;
  return `obc-${Date.now().toString(36)}-${flushCount}`;
}

export function connectVelmFrame(
  frame: () => Window | null,
  origin: string,
  listener: VelmFrameListener,
  host: MessageTarget = window,
): VelmFrameBridge {
  const flushes = new Map<string, (unsaved: boolean) => void>();
  let stopped = false;

  const post = (message: VelmHostMessage): boolean => {
    const target = frame();
    if (stopped || !target) return false;
    try {
      target.postMessage(message, origin);
      return true;
    } catch {
      return false;
    }
  };

  const answerSave = (id: string, file: VelmFileToSave | null) => {
    const save = listener.saveFile;
    if (!save) {
      post(velmFileSavedMessage(id, { saved: false }));
      return;
    }
    save(file).then(
      (outcome) => post(velmFileSavedMessage(id, outcome)),
      () => post(velmFileSavedMessage(id, { saved: false })),
    );
  };

  const receive = (event: MessageEvent) => {
    if (stopped || !isVelmFrameEvent(event, frame(), origin)) return;
    const message = readVelmFrameMessage(event.data);
    if (!message) return;
    switch (message.type) {
      case "hello":
        listener.hello(message.supported);
        return;
      case "ready":
        listener.ready();
        return;
      case "state":
        listener.state(message.board, message.unsaved);
        return;
      case "error":
        listener.error({ code: message.code, message: message.message, fatal: message.fatal });
        return;
      case "flushed":
        flushes.get(message.id)?.(message.unsaved);
        return;
      case "open-link":
        listener.openLink(message.url);
        return;
      case "save-file":
        answerSave(message.id, message.file);
        return;
      case "presentation":
        listener.presentation(message.active);
        return;
      case "settings":
        listener.settings?.(message.settings);
        return;
      case "open-settings":
        listener.openSettings?.();
        return;
    }
  };

  host.addEventListener("message", receive);

  return {
    init: (connection, theme) =>
      post(
        velmInitMessage(connection, theme, {
          files: listener.saveFile !== undefined,
          settings: listener.openSettings !== undefined,
        }),
      ),
    setTheme: (theme) => post(velmThemeMessage(theme)),
    openBoard: (id) => post(velmOpenBoardMessage(id)),
    setVisible: (visible) => post(velmVisibilityMessage(visible)),
    endPresentation: () => post(velmEndPresentationMessage()),
    getSettings: () => post(velmGetSettingsMessage()),
    setSetting: (key, value) => post(velmSetSettingMessage(key, value)),
    runCommand: (id) => post(velmRunCommandMessage(id)),
    flush: (limitMs = VELM_FLUSH_LIMIT_MS) =>
      new Promise<boolean>((resolve) => {
        const id = nextFlushId();
        let timer: number | undefined;
        const finish = (unsaved: boolean) => {
          window.clearTimeout(timer);
          flushes.delete(id);
          resolve(unsaved);
        };
        flushes.set(id, finish);
        if (!post(velmFlushMessage(id))) {
          finish(false);
          return;
        }
        timer = window.setTimeout(() => finish(true), limitMs);
      }),
    stop: () => {
      if (stopped) return;
      stopped = true;
      host.removeEventListener("message", receive);
      for (const finish of [...flushes.values()]) finish(true);
    },
  };
}
