import type { RemoteDesktopSession, RemoteViewerPermissions } from "@codebot/contracts/ipc";
import type { AppTextKey } from "@codebot/i18n";
import {
  Button,
  CircleDot,
  ConfirmDialog,
  DropdownMenu,
  Ellipsis,
  Keyboard,
  Lock,
  RotateCcw,
  Square,
} from "@codebot/ui";
import { useText } from "@codebot/ui/text";
import { type Accessor, createEffect, createSignal, onSettled, Show } from "solid-js";
import { z } from "zod";

const REMOTE_ACTIONS = ["lock", "restart", "ctrl-alt-del"] as const;
type RemoteAction = (typeof REMOTE_ACTIONS)[number];

const NOTICE_MS = 6_000;
const RECORDING_TICK_MS = 1_000;
const BLOB_URL_LIFETIME_MS = 60_000;

const permissionsSchema = z.object({
  control: z.boolean(),
  clipboard: z.boolean(),
  fileTransfer: z.boolean(),
  powerActions: z.boolean(),
});
const baseMessage = { source: z.literal("codebot-moonlight"), sessionId: z.string().min(1) };
const viewerPermissionsSchema = z.object({
  ...baseMessage,
  type: z.literal("viewer-permissions"),
  permissions: permissionsSchema,
  hostPlatform: z.enum(["darwin", "win32", "linux"]),
});
const actionResultSchema = z.object({
  ...baseMessage,
  type: z.literal("remote-action-result"),
  action: z.enum(REMOTE_ACTIONS),
  ok: z.boolean(),
  status: z.number(),
});
const recordingStateSchema = z.object({
  ...baseMessage,
  type: z.literal("recording-state"),
  state: z.enum(["started", "stopped", "failed"]),
});
const recordingFileSchema = z.object({
  ...baseMessage,
  type: z.literal("recording-file"),
  blob: z.instanceof(Blob),
  durationMs: z.number(),
  reason: z.string().optional(),
});

interface ViewerCapabilities {
  permissions: RemoteViewerPermissions;
  hostPlatform: "darwin" | "win32" | "linux";
}

export interface RemoteDesktopActions {
  capabilities: Accessor<ViewerCapabilities | null>;
  recording: Accessor<boolean>;
  elapsedSeconds: Accessor<number>;
  notice: Accessor<AppTextKey | null>;
  receive: (data: unknown) => boolean;
  send: (action: RemoteAction) => void;
  toggleRecording: () => void;
}

export function createRemoteDesktopActions(options: {
  frame: () => HTMLIFrameElement | undefined;
  session: () => RemoteDesktopSession | undefined;
  serverName: () => string;
}): RemoteDesktopActions {
  const [capabilities, setCapabilities] = createSignal<ViewerCapabilities | null>(null);
  const [recording, setRecording] = createSignal(false);
  const [elapsedSeconds, setElapsedSeconds] = createSignal(0);
  const [notice, setNotice] = createSignal<AppTextKey | null>(null);
  let noticeTimer: ReturnType<typeof setTimeout> | undefined;

  function showNotice(key: AppTextKey) {
    setNotice(key);
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => setNotice(null), NOTICE_MS);
  }

  function post(message: Record<string, string>) {
    const session = options.session();
    if (!session) return;
    const origin = new URL(session.viewerUrl).origin;
    if (origin === "null") return;
    options.frame()?.contentWindow?.postMessage({ source: "codebot", ...message }, origin);
  }

  createEffect(
    () => options.session()?.id,
    () => {
      setCapabilities(null);
      setRecording(false);
      setNotice(null);
    },
  );
  createEffect(
    () => recording(),
    (active) => {
      if (!active) return;
      setElapsedSeconds(0);
      const timer = setInterval(() => setElapsedSeconds((seconds) => seconds + 1), RECORDING_TICK_MS);
      return () => clearInterval(timer);
    },
  );
  onSettled(() => () => clearTimeout(noticeTimer));

  function receive(data: unknown): boolean {
    const session = options.session();
    const permissions = viewerPermissionsSchema.safeParse(data);
    if (permissions.success) {
      if (permissions.data.sessionId === session?.id) {
        setCapabilities({ permissions: permissions.data.permissions, hostPlatform: permissions.data.hostPlatform });
        setRecording(false);
      }
      return true;
    }
    const result = actionResultSchema.safeParse(data);
    if (result.success) {
      if (result.data.sessionId === session?.id && !result.data.ok)
        showNotice(
          result.data.status === 403
            ? "remoteDesktop.actions.notAllowed"
            : result.data.status === 501
              ? "remoteDesktop.actions.unavailable"
              : "remoteDesktop.actions.failed",
        );
      return true;
    }
    const state = recordingStateSchema.safeParse(data);
    if (state.success) {
      if (state.data.sessionId !== session?.id) return true;
      setRecording(state.data.state === "started");
      if (state.data.state === "failed") showNotice("remoteDesktop.recording.failed");
      return true;
    }
    const file = recordingFileSchema.safeParse(data);
    if (file.success) {
      if (file.data.sessionId === session?.id) {
        saveRecording(file.data.blob, options.serverName());
        if (file.data.reason === "limit") showNotice("remoteDesktop.recording.limit");
      }
      return true;
    }
    return false;
  }

  return {
    capabilities,
    recording,
    elapsedSeconds,
    notice,
    receive,
    send: (action) => post({ type: "remote-action", action }),
    toggleRecording: () => post({ type: "remote-recording", action: recording() ? "stop" : "start" }),
  };
}

function saveRecording(blob: Blob, serverName: string) {
  const name = serverName.replace(/[^\p{L}\p{N}]+/gu, "-").replace(/^-+|-+$/g, "") || "remote";
  const stamp = new Date().toISOString().replace(/[:.]/g, "-");
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = `codebot-${name}-${stamp}.webm`;
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), BLOB_URL_LIFETIME_MS);
}

function clock(seconds: number): string {
  const minutes = Math.floor(seconds / 60);
  return `${minutes}:${String(seconds % 60).padStart(2, "0")}`;
}

export function RemoteDesktopActionControls(props: {
  actions: RemoteDesktopActions;
  serverName: string;
  disabled: boolean;
}) {
  const { t } = useText();
  const [confirmingRestart, setConfirmingRestart] = createSignal(false);
  const power = () => props.actions.capabilities()?.permissions.powerActions === true;
  const ctrlAltDel = () => {
    const capabilities = props.actions.capabilities();
    return capabilities?.permissions.control === true && capabilities.hostPlatform === "win32";
  };

  return (
    <>
      <Show when={props.actions.notice()}>
        {(key) => (
          <span class="remote-desktop-action-notice" role="status">
            {t(key())}
          </span>
        )}
      </Show>
      <Show when={props.actions.recording()}>
        <span class="remote-desktop-recording-indicator" role="status">
          <span class="remote-desktop-recording-dot" aria-hidden="true" />
          {t("remoteDesktop.recording.active", { time: clock(props.actions.elapsedSeconds()) })}
        </span>
      </Show>
      <Show when={props.actions.capabilities()}>
        <Button
          type="button"
          class="remote-desktop-record-button"
          size="icon-sm"
          variant="ghost"
          disabled={props.disabled}
          aria-pressed={props.actions.recording() ? "true" : "false"}
          aria-label={
            props.actions.recording() ? t("remoteDesktop.recording.stop") : t("remoteDesktop.recording.start")
          }
          title={props.actions.recording() ? t("remoteDesktop.recording.stop") : t("remoteDesktop.recording.start")}
          onClick={() => props.actions.toggleRecording()}
        >
          <Show when={props.actions.recording()} fallback={<CircleDot size={14} aria-hidden="true" />}>
            <Square size={14} aria-hidden="true" />
          </Show>
        </Button>
      </Show>
      <Show when={power() || ctrlAltDel()}>
        <DropdownMenu.Root placement="bottom-end" gutter={4}>
          <DropdownMenu.Trigger
            class="remote-desktop-actions-trigger no-drag"
            aria-label={t("remoteDesktop.actions.label")}
            title={t("remoteDesktop.actions.label")}
            disabled={props.disabled}
          >
            <Ellipsis size={14} aria-hidden="true" />
          </DropdownMenu.Trigger>
          <DropdownMenu.Portal>
            <DropdownMenu.Content
              class="ui-action-menu remote-desktop-actions-menu"
              aria-label={t("remoteDesktop.actions.label")}
            >
              <Show when={power()}>
                <DropdownMenu.Item onSelect={() => props.actions.send("lock")}>
                  <Lock aria-hidden="true" />
                  <span>{t("remoteDesktop.actions.lock")}</span>
                </DropdownMenu.Item>
                <DropdownMenu.Item onSelect={() => setConfirmingRestart(true)}>
                  <RotateCcw aria-hidden="true" />
                  <span>{t("remoteDesktop.actions.restart")}</span>
                </DropdownMenu.Item>
              </Show>
              <Show when={ctrlAltDel()}>
                <DropdownMenu.Item onSelect={() => props.actions.send("ctrl-alt-del")}>
                  <Keyboard aria-hidden="true" />
                  <span>{t("remoteDesktop.actions.ctrlAltDel")}</span>
                </DropdownMenu.Item>
              </Show>
            </DropdownMenu.Content>
          </DropdownMenu.Portal>
        </DropdownMenu.Root>
      </Show>
      <ConfirmDialog
        open={confirmingRestart()}
        tone="destructive"
        title={t("remoteDesktop.actions.restartTitle", { name: props.serverName })}
        description={t("remoteDesktop.actions.restartDescription")}
        confirmLabel={t("remoteDesktop.actions.restartConfirm")}
        initialFocus="cancel"
        onCancel={() => setConfirmingRestart(false)}
        onConfirm={() => {
          setConfirmingRestart(false);
          props.actions.send("restart");
        }}
      />
    </>
  );
}
