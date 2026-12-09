import type { RemoteDesktopErrorCode, RemoteDesktopSession, ServerSummary } from "@codebot/contracts/ipc";
import {
  ArrowLeft,
  Button,
  Monitor,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  Upload,
  Volume2,
  VolumeX,
} from "@codebot/ui";
import { AgentAvatar } from "@codebot/ui/features/agents/AgentAvatar";
import { useText } from "@codebot/ui/text";
import { type JSX, Portal } from "@solidjs/web";
import { createEffect, createMemo, createSignal, onSettled, Show, untrack } from "solid-js";
import { z } from "zod";
import { RemoteTransferPanel } from "./RemoteTransferPanel";
import { createRemoteDesktopActions, RemoteDesktopActionControls } from "./remote-desktop-actions";
import { createFrameFileBridge } from "./remote-file-bridge";
import {
  collectDroppedItems,
  dropEntries,
  RemoteFileTransferClient,
  type RemoteFileTransport,
  type RemoteTransferJob,
} from "./remote-file-transfer-client";
import {
  postStreamQuality,
  RemoteDesktopQualityControl,
  type RemoteDesktopStreamQuality,
  STREAM_QUALITY_CHANGE_LABEL,
  type StreamQualityChange,
  type StreamQualityInfo,
  streamQualityMessageSchema,
  viewerSourceWithQuality,
} from "./stream-quality";

export type { RemoteDesktopStreamQuality } from "./stream-quality";

interface RemoteDesktopWorkspaceProps {
  mount?: HTMLElement | undefined;
  testControls?: JSX.Element;
  viewOnly?: boolean;
  quality?: RemoteDesktopStreamQuality | undefined;
  onQualityChange?: ((quality: RemoteDesktopStreamQuality) => void) | undefined;
  onViewerState?: (state: ViewerState) => void;
  onRemoteCopy?: ((text: string) => void) | undefined;
  onRemoteCopyImage?: ((png: Blob) => void) | undefined;
  audioMuted?: boolean;
  onAudioMutedChange?: ((muted: boolean) => void) | undefined;
  fileTransferTransport?: RemoteFileTransport | undefined;
  visible: boolean;
  platform: "darwin" | "win32" | "linux";
  server: ServerSummary;
  session: RemoteDesktopSession | undefined;
  connecting: boolean;
  connectionError: string | null;
  connectionErrorCode: RemoteDesktopErrorCode | null;
  onHide: () => void;
  onDisconnect: () => Promise<void>;
  onRetry: () => Promise<void>;
  onSelectDisplay: (serverId: string, displayId: string) => Promise<void>;
}

type ViewerState = "idle" | "connecting" | "connected" | "error";
const STREAM_READY_TIMEOUT_MS = 60_000;
type RemoteDisplay = RemoteDesktopSession["displays"][number];
const viewerMessageSchema = z.object({
  source: z.literal("codebot-moonlight"),
  type: z.literal("viewer-state"),
  sessionId: z.string().min(1),
  state: z.enum(["connecting", "connected", "error"]),
  transport: z.enum(["p2p", "relay"]).optional(),
  message: z.string().optional(),
});
const viewerCopySchema = z.object({
  source: z.literal("codebot-moonlight"),
  type: z.literal("clipboard"),
  sessionId: z.string().min(1),
  text: z.string().min(1).max(1_048_576),
});
const viewerCopyImageSchema = z.object({
  source: z.literal("codebot-moonlight"),
  type: z.literal("clipboard-image"),
  sessionId: z.string().min(1),
  image: z
    .instanceof(Blob)
    .refine((blob) => blob.type === "image/png" && blob.size > 0 && blob.size <= 20 * 1024 * 1024),
});
const viewerFileDragSchema = z.object({
  source: z.literal("codebot-moonlight"),
  type: z.literal("file-drag"),
  sessionId: z.string().min(1),
});
const viewerAudioSchema = z.object({
  source: z.literal("codebot-moonlight"),
  type: z.literal("viewer-audio"),
  sessionId: z.string().min(1),
});

export function RemoteDesktopWorkspace(props: RemoteDesktopWorkspaceProps) {
  const { t, errorMessage } = useText();
  const [viewerState, setViewerState] = createSignal<ViewerState>("idle");
  const [viewerError, setViewerError] = createSignal<string | null>(null);
  const [actionBusy, setActionBusy] = createSignal<"retry" | "disconnect" | "display" | null>(null);
  let workspaceElement: HTMLElement | undefined;
  let viewerFrame: HTMLIFrameElement | undefined;
  let activeSessionId = "";
  const [audioSessionId, setAudioSessionId] = createSignal<string | null>(null);
  const viewerHasAudio = createMemo(() => audioSessionId() !== null && audioSessionId() === props.session?.id);

  const [transferJobs, setTransferJobs] = createSignal<readonly RemoteTransferJob[]>([]);
  const [fileTransferEnabled, setFileTransferEnabled] = createSignal(false);
  const [fileDragging, setFileDragging] = createSignal(false);
  const canSendFiles = createMemo(() => fileTransferEnabled() && !props.viewOnly);
  let dragTimer: ReturnType<typeof setTimeout> | undefined;
  const fileBridge = createFrameFileBridge({
    target: () => {
      const session = props.session;
      const target = viewerFrame?.contentWindow;
      const origin = session ? new URL(session.viewerUrl).origin : "null";
      return target && origin !== "null" ? { window: target, origin } : null;
    },
    sessionId: () => props.session?.id,
  });
  const fileClient = new RemoteFileTransferClient({
    transport: (request) => (props.fileTransferTransport ?? fileBridge.transport)(request),
    onChange: setTransferJobs,
  });
  createEffect(
    () => props.session?.id,
    (sessionId) => {
      setFileTransferEnabled(false);
      if (!sessionId) return;
      return () => {
        fileClient.cancelAll();
        fileClient.clearFinished();
      };
    },
  );
  createEffect(
    () => (viewerState() === "connected" ? props.session?.id : null),
    (sessionId) => {
      if (!sessionId) return;
      let current = true;
      void fileClient.config().then((config) => {
        if (current) setFileTransferEnabled(config?.enabled === true);
      });
      return () => {
        current = false;
      };
    },
  );
  const stopFileDrag = () => {
    clearTimeout(dragTimer);
    setFileDragging(false);
  };
  const showFileDrag = () => {
    if (!canSendFiles()) return;
    setFileDragging(true);
    clearTimeout(dragTimer);
    dragTimer = setTimeout(() => setFileDragging(false), 10_000);
  };
  const hasFiles = (event: DragEvent) => event.dataTransfer?.types.includes("Files") === true;
  const dropFiles = (event: DragEvent) => {
    event.preventDefault();
    stopFileDrag();
    if (!canSendFiles() || !event.dataTransfer) return;
    const entries = dropEntries(event.dataTransfer);
    void collectDroppedItems(entries).then((items) => fileClient.enqueue(items));
  };
  const pickFiles = () => {
    const picker = document.createElement("input");
    picker.type = "file";
    picker.multiple = true;
    picker.addEventListener("change", () => {
      const files = Array.from(picker.files ?? []);
      if (files.length > 0) fileClient.enqueue(files.map((file) => ({ file })));
    });
    picker.click();
  };

  const remoteActions = createRemoteDesktopActions({
    frame: () => viewerFrame,
    session: () => props.session,
    serverName: () => props.server.name,
  });
  const [quality, setQuality] = createSignal<RemoteDesktopStreamQuality>(untrack(() => props.quality ?? "auto"));
  const [streamInfo, setStreamInfo] = createSignal<StreamQualityInfo | null>(null);
  const [streamChange, setStreamChange] = createSignal<StreamQualityChange | null>(null);

  const viewerSource = createMemo(() => {
    const session = props.session;
    return session ? viewerSourceWithQuality(session, untrack(quality)) : undefined;
  });
  const connectingText = createMemo(() => {
    const change = streamChange();
    return change ? t(STREAM_QUALITY_CHANGE_LABEL[change]) : t("common.connecting");
  });
  createEffect(
    () => props.quality,
    (next) => {
      if (!next || next === quality()) return;
      setQuality(next);
      if (streamInfo()) postStreamQuality(viewerFrame, props.session, next);
    },
  );
  createEffect(
    () => props.session?.id,
    () => {
      setStreamInfo(null);
      setStreamChange(null);
    },
  );

  function selectQuality(next: RemoteDesktopStreamQuality) {
    if (next === quality()) return;
    setQuality(next);
    props.onQualityChange?.(next);
    postStreamQuality(viewerFrame, props.session, next);
  }

  function receiveStreamQuality(message: z.infer<typeof streamQualityMessageSchema>) {
    if (message.change) {
      setStreamChange(message.change);
      setViewerState("connecting");
      setViewerError(null);
      return;
    }
    setStreamInfo({ mode: message.mode, width: message.width, height: message.height, fps: message.fps });
    if (message.mode !== quality()) postStreamQuality(viewerFrame, props.session, quality());
  }
  const effectiveState = createMemo<ViewerState>(() => {
    if (props.connectionError) return "error";
    if (props.connecting) return "connecting";
    return viewerState();
  });
  const failureCode = createMemo<RemoteDesktopErrorCode | null>(
    () => props.connectionErrorCode ?? props.session?.errorCode ?? null,
  );
  const displays = createMemo(() => props.session?.displays ?? []);
  const selectedDisplay = createMemo(() =>
    displays().find((display) => display.id === props.session?.selectedDisplayId),
  );
  createEffect(
    () => props.visible,
    (visible) => {
      if (!workspaceElement) return;
      workspaceElement.inert = !visible;
      if (visible) requestAnimationFrame(() => workspaceElement?.focus());
    },
  );

  createEffect(
    () => ({ session: props.session, connecting: props.connecting, connectionError: props.connectionError }),
    ({ session, connecting, connectionError }) => {
      if (!session) {
        if (!connecting) {
          activeSessionId = "";
          setViewerState(connectionError ? "error" : "idle");
        }
        return;
      }
      if (session.id !== activeSessionId) {
        activeSessionId = session.id;
        setViewerError(null);
        setViewerState(
          session.phase === "connected" ? "connected" : session.phase === "error" ? "error" : "connecting",
        );
      } else if (session.phase === "connected" || session.phase === "error") {
        setViewerState(session.phase);
      }
    },
  );

  createEffect(
    () => (props.session && !props.connecting && viewerState() === "connecting" ? props.session.id : null),
    (sessionId) => {
      if (!sessionId) return;
      const timer = setTimeout(() => {
        setViewerState("error");
        setViewerError(t("remoteDesktop.streamNotReady"));
        props.onViewerState?.("error");
      }, STREAM_READY_TIMEOUT_MS);
      return () => clearTimeout(timer);
    },
  );

  const receiveViewerState = (event: MessageEvent) => {
    const session = props.session;
    if (!session || event.source !== viewerFrame?.contentWindow || event.origin !== new URL(session.viewerUrl).origin) {
      return;
    }
    if (fileBridge.receive(event.data)) return;
    const fileDrag = viewerFileDragSchema.safeParse(event.data);
    if (fileDrag.success) {
      if (fileDrag.data.sessionId === session.id) showFileDrag();
      return;
    }
    if (remoteActions.receive(event.data)) return;
    const audio = viewerAudioSchema.safeParse(event.data);
    if (audio.success) {
      if (audio.data.sessionId !== session.id) return;
      setAudioSessionId(session.id);
      sendAudioSetting();
      return;
    }
    const copy = viewerCopySchema.safeParse(event.data);
    if (copy.success) {
      if (copy.data.sessionId === session.id) props.onRemoteCopy?.(copy.data.text);
      return;
    }
    const copyImage = viewerCopyImageSchema.safeParse(event.data);
    if (copyImage.success) {
      if (copyImage.data.sessionId === session.id) props.onRemoteCopyImage?.(copyImage.data.image);
      return;
    }
    const streamQuality = streamQualityMessageSchema.safeParse(event.data);
    if (streamQuality.success) {
      if (streamQuality.data.sessionId === session.id) receiveStreamQuality(streamQuality.data);
      return;
    }
    const parsed = viewerMessageSchema.safeParse(event.data);
    if (!parsed.success || parsed.data.sessionId !== session.id) return;
    if (parsed.data.state !== "connecting") setStreamChange(null);
    setViewerState(parsed.data.state);
    props.onViewerState?.(parsed.data.state);
    setViewerError(
      parsed.data.state === "error" ? errorMessage(parsed.data.message, t("remoteDesktop.controlFailed")) : null,
    );
  };
  const sendCopySetting = () => {
    const session = props.session;
    if (!session) return;
    viewerFrame?.contentWindow?.postMessage(
      { source: "codebot", type: "clipboard-sync", enabled: props.onRemoteCopy !== undefined },
      new URL(session.viewerUrl).origin,
    );
  };
  createEffect(
    () => props.onRemoteCopy !== undefined,
    () => sendCopySetting(),
  );
  const sendAudioSetting = () => {
    const session = props.session;
    if (!session) return;
    const viewerOrigin = new URL(session.viewerUrl).origin;
    if (viewerOrigin === "null") return;
    viewerFrame?.contentWindow?.postMessage(
      { source: "codebot", type: "audio", muted: props.audioMuted === true },
      viewerOrigin,
    );
  };
  createEffect(
    () => props.audioMuted === true,
    () => sendAudioSetting(),
  );
  onSettled(() => {
    window.addEventListener("message", receiveViewerState);
    return () => window.removeEventListener("message", receiveViewerState);
  });

  async function retry() {
    if (actionBusy()) return;
    setActionBusy("retry");
    setViewerError(null);
    setViewerState("connecting");
    try {
      await props.onRetry();
    } catch (error) {
      setViewerState("error");
      setViewerError(errorMessage(error, t("remoteDesktop.startFailed")));
    } finally {
      setActionBusy(null);
    }
  }

  async function disconnect() {
    if (actionBusy()) return;
    setActionBusy("disconnect");
    setViewerError(null);
    try {
      await props.onDisconnect();
    } catch (error) {
      setViewerState("error");
      setViewerError(errorMessage(error, t("remoteDesktop.disconnectFailed")));
      setActionBusy(null);
    }
  }

  async function selectDisplay(displayId: string) {
    if (actionBusy()) return;
    setActionBusy("display");
    setViewerState("connecting");
    setViewerError(null);
    try {
      await props.onSelectDisplay(props.server.id, displayId);
    } catch (error) {
      setViewerState("error");
      setViewerError(errorMessage(error, t("remoteDesktop.switchDisplayFailed")));
    } finally {
      setActionBusy(null);
    }
  }

  return (
    <Portal mount={props.mount ?? document.body}>
      <main
        ref={(element) => (workspaceElement = element)}
        class={[
          "remote-desktop-workspace",
          `remote-desktop-workspace-${props.platform}`,
          { "remote-desktop-workspace-visible": props.visible },
        ]}
        aria-hidden={props.visible ? undefined : "true"}
        aria-label={t("remoteDesktop.workspaceLabel")}
        tabindex={-1}
      >
        <header class="window-drag remote-desktop-header">
          <Show when={!props.testControls}>
            <Show when={displays().length > 1}>
              <div class="no-drag remote-desktop-display-controls">
                <Select<RemoteDisplay>
                  class="remote-desktop-display-select"
                  options={displays()}
                  optionValue="id"
                  optionTextValue="label"
                  value={selectedDisplay()}
                  disabled={actionBusy() !== null}
                  onChange={(display) => display && void selectDisplay(display.id)}
                  itemComponent={(item) => <SelectItem item={item.item}>{item.item.rawValue.label}</SelectItem>}
                >
                  <SelectTrigger size="sm" aria-label={t("remoteDesktop.displayLabel")}>
                    <SelectValue<RemoteDisplay>>
                      {(state) => state.selectedOption()?.label ?? t("remoteDesktop.selectDisplay")}
                    </SelectValue>
                  </SelectTrigger>
                  <SelectContent class="remote-desktop-display-select-content" />
                </Select>
              </div>
            </Show>
            <Show when={streamInfo()}>
              {(info) => (
                <RemoteDesktopQualityControl
                  quality={quality()}
                  info={info()}
                  disabled={actionBusy() !== null || streamChange() !== null}
                  onChange={selectQuality}
                />
              )}
            </Show>
            <div class="no-drag remote-desktop-actions">
              <RemoteDesktopActionControls
                actions={remoteActions}
                serverName={props.server.name}
                disabled={actionBusy() !== null || effectiveState() !== "connected"}
              />
              <Show when={canSendFiles()}>
                <Button
                  type="button"
                  class="remote-desktop-send-file-button"
                  size="icon-sm"
                  variant="ghost"
                  aria-label={t("remoteDesktop.sendFileTitle", { name: props.server.name })}
                  title={t("remoteDesktop.sendFile")}
                  onClick={pickFiles}
                >
                  <Upload size={14} aria-hidden="true" />
                </Button>
              </Show>
              <Show when={viewerHasAudio() && props.onAudioMutedChange}>
                {(changeAudioMuted) => (
                  <Button
                    type="button"
                    class="remote-desktop-sound-button"
                    size="icon-sm"
                    variant="ghost"
                    aria-pressed={props.audioMuted ? "true" : "false"}
                    aria-label={props.audioMuted ? t("remoteDesktop.unmuteSound") : t("remoteDesktop.muteSound")}
                    title={props.audioMuted ? t("remoteDesktop.unmuteSound") : t("remoteDesktop.muteSound")}
                    onClick={() => changeAudioMuted()(!props.audioMuted)}
                  >
                    <Show when={props.audioMuted} fallback={<Volume2 size={14} aria-hidden="true" />}>
                      <VolumeX size={14} aria-hidden="true" />
                    </Show>
                  </Button>
                )}
              </Show>
              <Button
                type="button"
                class="remote-desktop-back-button"
                size="sm"
                variant="ghost"
                data-cuelume-tap="navigate"
                onClick={props.onHide}
              >
                <ArrowLeft size={14} aria-hidden="true" />
                {t("remoteDesktop.backToCodeBot")}
              </Button>
              <Button
                type="button"
                class="remote-desktop-disconnect-button"
                size="sm"
                variant="ghost"
                disabled={actionBusy() !== null}
                loading={actionBusy() === "disconnect"}
                onClick={() => void disconnect()}
              >
                {t("remoteDesktop.disconnect")}
              </Button>
            </div>
          </Show>
          <Show when={props.testControls}>
            <div class="no-drag remote-desktop-actions">{props.testControls}</div>
          </Show>
        </header>
        <section
          class="remote-desktop-stage"
          aria-label={t("remoteDesktop.viewerTitle")}
          onDragEnter={(event) => hasFiles(event) && showFileDrag()}
          onDragOver={(event) => hasFiles(event) && canSendFiles() && event.preventDefault()}
        >
          <Show when={viewerSource()}>
            {(source) => (
              <iframe
                ref={(element) => (viewerFrame = element)}
                class="remote-desktop-viewer"
                title={t("remoteDesktop.viewerTitle")}
                inert={props.viewOnly}
                tabindex={props.viewOnly ? -1 : undefined}
                src={source()}
                sandbox="allow-scripts allow-forms allow-same-origin allow-pointer-lock"
                allow="fullscreen; keyboard-map; autoplay"
                onLoad={() => {
                  setViewerState("connecting");
                  fileBridge.reset();
                  sendCopySetting();
                }}
                onError={() => {
                  setViewerState("error");
                  setViewerError(t("remoteDesktop.viewerLoadFailed"));
                  props.onViewerState?.("error");
                }}
              />
            )}
          </Show>
          <Show when={fileDragging()}>
            <section
              class="remote-desktop-drop-overlay"
              aria-label={t("remoteDesktop.dropToSend", { name: props.server.name })}
              onDragOver={(event) => {
                event.preventDefault();
                if (event.dataTransfer) event.dataTransfer.dropEffect = "copy";
              }}
              onDragLeave={stopFileDrag}
              onDrop={dropFiles}
            >
              {t("remoteDesktop.dropToSend", { name: props.server.name })}
            </section>
          </Show>
          <RemoteTransferPanel
            jobs={transferJobs()}
            onCancel={(id) => fileClient.cancel(id)}
            onClear={() => fileClient.clearFinished()}
          />
          <Show when={props.server.state !== "online"}>
            <DesktopEmptyState
              title={t("remoteDesktop.hostOfflineTitle")}
              message={t("remoteDesktop.hostOfflineMessage")}
            />
          </Show>
          <Show when={effectiveState() === "connecting"}>
            <div class="remote-desktop-overlay" role="status">
              <AgentAvatar
                seed={`${props.server.id}:remote-desktop-connecting`}
                hue={215}
                mood="connecting"
                class="remote-desktop-connecting-avatar"
              />
              <strong>{connectingText()}</strong>
            </div>
          </Show>
          <Show when={effectiveState() === "error" || props.session?.errorCode}>
            <div class="remote-desktop-overlay remote-desktop-error" role="alert">
              <Show
                when={failureCode() === "host_permissions_required"}
                fallback={
                  <>
                    <strong>{t("remoteDesktop.openFailed")}</strong>
                    <span>
                      {errorMessage(
                        viewerError() ?? props.connectionError ?? props.session?.message,
                        t("remoteDesktop.controlFailed"),
                      )}
                    </span>
                  </>
                }
              >
                <strong>{t("remoteDesktop.notSharingTitle", { name: props.server.name })}</strong>
                <span>{t("remoteDesktop.notSharingDescription")}</span>
              </Show>
              <Button variant="outline" type="button" loading={actionBusy() === "retry"} onClick={() => void retry()}>
                {t("common.tryAgain")}
              </Button>
            </div>
          </Show>
        </section>
      </main>
    </Portal>
  );
}

function DesktopEmptyState(props: { title: string; message: string }) {
  return (
    <div class="remote-desktop-overlay">
      <span class="remote-desktop-empty-mark">
        <Monitor aria-hidden="true" />
      </span>
      <strong>{props.title}</strong>
      <span>{props.message}</span>
    </div>
  );
}
