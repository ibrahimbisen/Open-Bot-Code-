import type { RemoteDesktopSession } from "@codebot/contracts/ipc";
import { RemoteDesktopWorkspace } from "@codebot/ui/features/remote-desktop/RemoteDesktopWorkspace";
import { fn } from "storybook/test";
import type { Meta, StoryObj } from "storybook-solidjs-vite";
import macDesktopMock from "./assets/remote-desktop-mac-mock.png";
import { STORY_SERVERS } from "./fixtures";

const remoteServer = STORY_SERVERS.find((server) => server.kind === "remote");
if (!remoteServer) throw new Error("The remote desktop story requires a remote server fixture.");

const server = { ...remoteServer, state: "online" as const, remoteDesktopAvailable: true };
const sessionId = "storybook-remote-desktop";
const session: RemoteDesktopSession = {
  id: sessionId,
  serverId: server.id,
  viewerUrl: createMockViewerUrl(macDesktopMock, sessionId),
  viewerGrant: "storybook-grant",
  displays: [
    { id: "1", label: "Built-in Retina Display", width: 3024, height: 1964, primary: true },
    { id: "2", label: "LG HDR WFHD", width: 2560, height: 1080, primary: false },
    { id: "3", label: "Studio Display", width: 5120, height: 2880, primary: false },
    { id: "4", label: "iPad Pro — Sidecar", width: 2732, height: 2048, primary: false },
  ],
  selectedDisplayId: "1",
  phase: "connected",
  transport: "p2p",
  errorCode: null,
  message: "Remote control connected.",
  createdAt: "2026-08-21T12:00:00.000Z",
  grantExpiresAt: "2026-08-21T12:01:00.000Z",
};

const STORY_QUALITY = { mode: "auto", width: 3024, height: 1964, fps: 60 } as const;

const args: Parameters<typeof RemoteDesktopWorkspace>[0] = {
  visible: true,
  platform: "darwin",
  server,
  session,
  connecting: false,
  connectionError: null,
  connectionErrorCode: null,
  onHide: fn(),
  onRetry: fn(async () => undefined),
  onSelectDisplay: fn(async () => undefined),
  onDisconnect: fn(async () => undefined),
};

const meta = {
  title: "Team/RemoteDesktopWorkspace",
  component: RemoteDesktopWorkspace,
  args,
  decorators: [(Story) => <div style="height: 720px; background: var(--codebot-bg-canvas);">{Story()}</div>],
  parameters: { layout: "fullscreen" },
} satisfies Meta<typeof RemoteDesktopWorkspace>;

export default meta;
type Story = StoryObj<typeof meta>;

export const ConnectedP2P: Story = {};

export const ConnectedWithSound: Story = {
  args: {
    session: { ...session, viewerUrl: createMockViewerUrl(macDesktopMock, sessionId, { audio: true }) },
    audioMuted: false,
    onAudioMutedChange: fn(),
  },
};

export const ConnectedSoundMuted: Story = {
  args: {
    session: { ...session, viewerUrl: createMockViewerUrl(macDesktopMock, sessionId, { audio: true }) },
    audioMuted: true,
    onAudioMutedChange: fn(),
  },
};

export const ConnectedAutoQuality: Story = {
  args: {
    session: { ...session, viewerUrl: createMockViewerUrl(macDesktopMock, sessionId, { quality: STORY_QUALITY }) },
    quality: "auto",
    onQualityChange: fn(),
  },
};

export const LoweringQuality: Story = {
  args: {
    session: {
      ...session,
      viewerUrl: createMockViewerUrl(macDesktopMock, sessionId, { quality: STORY_QUALITY, change: "lower" }),
    },
    quality: "auto",
    onQualityChange: fn(),
  },
};

const storyFileTransport: NonNullable<Parameters<typeof RemoteDesktopWorkspace>[0]["fileTransferTransport"]> = async (
  request,
) => {
  const json = (status: number, value: unknown) => ({ status, body: JSON.stringify(value) });
  if (request.path.endsWith("/config")) {
    return json(200, {
      enabled: true,
      chunkBytes: 1_048_576,
      maxFileBytes: 4 * 1024 ** 3,
      maxDropBytes: 20 * 1024 ** 3,
      maxDropFiles: 5000,
    });
  }
  await new Promise((resolve) => setTimeout(resolve, 400));
  if (request.method === "POST" && request.path.endsWith("/uploads")) {
    return json(200, { uploadId: "story-upload", chunkBytes: 1_048_576, receivedBytes: 0, finalName: "story.txt" });
  }
  if (request.method === "PUT") {
    const offset = Number(new URL(request.path, "http://story.invalid").searchParams.get("offset"));
    const size = request.body instanceof Blob ? request.body.size : 0;
    return json(200, { receivedBytes: offset + size });
  }
  return json(200, { finalName: "story.txt", bytes: 0 });
};

export const ConnectedFileTransfer: Story = {
  args: { fileTransferTransport: storyFileTransport },
};

export const ConnectedWithPowerActions: Story = {
  args: {
    session: {
      ...session,
      viewerUrl: createMockViewerUrl(macDesktopMock, sessionId, {
        permissions: { control: true, clipboard: true, fileTransfer: true, powerActions: true },
        hostPlatform: "win32",
      }),
    },
  },
};

export const ConnectedRecording: Story = {
  args: {
    session: {
      ...session,
      viewerUrl: createMockViewerUrl(macDesktopMock, sessionId, {
        permissions: { control: true, clipboard: true, fileTransfer: true, powerActions: false },
        hostPlatform: "darwin",
        recording: true,
      }),
    },
  },
};

export const ConnectedSingleDisplay: Story = {
  args: {
    session: { ...session, displays: session.displays.slice(0, 1) },
  },
};

export const Connecting: Story = {
  args: {
    session: { ...session, phase: "connecting", transport: "unknown", message: "Connecting through Sunshine…" },
    connecting: true,
  },
};

export const ConnectionError: Story = {
  args: {
    session: undefined,
    connectionError: "The direct P2P connection could not start.",
  },
};

export const ScreenRecordingBlocked: Story = {
  args: {
    session: undefined,
    connectionError: "The host has not allowed CodeBot to record its screen.",
    connectionErrorCode: "host_permissions_required",
  },
};

export const UpdateRequired: Story = {
  args: { server: { ...server, remoteDesktopAvailable: false }, session: undefined },
};

function createMockViewerUrl(
  imageUrl: string,
  id: string,
  options: {
    audio?: boolean;
    quality?: typeof STORY_QUALITY;
    change?: "lower" | "raise" | "mode";
    permissions?: { control: boolean; clipboard: boolean; fileTransfer: boolean; powerActions: boolean };
    hostPlatform?: "darwin" | "win32" | "linux";
    recording?: boolean;
  } = {},
) {
  const absoluteImageUrl = new URL(imageUrl, window.location.origin).href;
  const viewerState = JSON.stringify({
    source: "codebot-moonlight",
    type: "viewer-state",
    sessionId: id,
    state: "connected",
    transport: "p2p",
    message: "Remote control connected.",
  });
  const viewerPermissions = options.permissions
    ? JSON.stringify({
        source: "codebot-moonlight",
        type: "viewer-permissions",
        sessionId: id,
        permissions: options.permissions,
        hostPlatform: options.hostPlatform ?? "darwin",
      })
    : "";
  const recordingState = JSON.stringify({
    source: "codebot-moonlight",
    type: "recording-state",
    sessionId: id,
    state: "started",
  });
  const viewerAudio = JSON.stringify({ source: "codebot-moonlight", type: "viewer-audio", sessionId: id });
  const streamQuality = options.quality
    ? JSON.stringify({ source: "codebot-moonlight", type: "stream-quality", sessionId: id, ...options.quality })
    : "";
  const streamChange = options.quality
    ? JSON.stringify({
        source: "codebot-moonlight",
        type: "stream-quality",
        sessionId: id,
        ...options.quality,
        change: options.change,
      })
    : "";
  const html = `<!doctype html>
<html>
  <head>
    <meta charset="utf-8" />
    <style>
      * { box-sizing: border-box; }
      html, body { width: 100%; height: 100%; margin: 0; overflow: hidden; background: #050507; }
      img { display: block; width: 100%; height: 100%; object-fit: contain; }
    </style>
  </head>
  <body>
    <img src="${absoluteImageUrl}" alt="Mock Mac desktop" />
    <script>
      window.addEventListener("load", () => {
        setTimeout(() => parent.postMessage(${viewerState}, "*"), 0);
        ${viewerPermissions ? `setTimeout(() => parent.postMessage(${viewerPermissions}, "*"), 0);` : ""}
        ${options.recording ? `setTimeout(() => parent.postMessage(${recordingState}, "*"), 50);` : ""}
        ${options.audio ? `setTimeout(() => parent.postMessage(${viewerAudio}, "*"), 0);` : ""}
        ${streamQuality ? `setTimeout(() => parent.postMessage(${streamQuality}, "*"), 0);` : ""}
        ${options.change ? `setTimeout(() => parent.postMessage(${streamChange}, "*"), 50);` : ""}
      });
    </script>
  </body>
</html>`;
  return `data:text/html;charset=utf-8,${encodeURIComponent(html)}`;
}
