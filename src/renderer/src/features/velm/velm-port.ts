import type { CodeBotDesktopApi, VelmConnectInfo, VelmOpenedBoard, VelmStatus } from "@codebot/contracts/ipc";
import { actionToast } from "../../action-toast";
import type { VelmBoard, VelmConnection } from "./velm-embed-protocol";
import { isVelmStageManifest, VELM_STAGE_MANIFEST, velmStagePath } from "./velm-stage";

export type VelmHostStatus =
  | { readonly state: "disabled" | "stopped" | "starting" }
  | { readonly state: "running"; readonly generation: number | null }
  | { readonly state: "failed"; readonly message: string | null };

export interface VelmLiveConnection extends VelmConnection {
  readonly generation: number | null;
}

export interface VelmHost {
  readonly status: () => Promise<VelmHostStatus>;
  readonly connect: () => Promise<VelmLiveConnection>;
  readonly restart: () => Promise<VelmHostStatus>;
  readonly onStatus: (listener: (status: VelmHostStatus) => void) => () => void;
  readonly openBoard: (id: string) => Promise<VelmBoard>;
  readonly newBoard: (title: string | null) => Promise<VelmBoard>;
  readonly onOpenRequest: (listener: (id: string) => void) => () => void;
  readonly takePendingOpen: () => Promise<string | null>;
  readonly onFlushRequest: (listener: (id: number) => void) => () => void;
  readonly flushDone: (id: number, unsaved: boolean) => Promise<void>;
  readonly saveFile?: (file: VelmHostFile) => Promise<boolean>;
}

export interface VelmHostFile {
  readonly name: string;
  readonly mime: string;
  readonly bytes: Uint8Array;
}

export type VelmGpuSupport = "yes" | "no" | "unknown";

export interface VelmPort {
  readonly host: VelmHost | null;
  readonly openUrl: (url: string) => Promise<void>;
  readonly readStage: () => Promise<boolean>;
  readonly probeGpu: () => Promise<VelmGpuSupport>;
  readonly showError: (title: string, detail: string | null) => void;
}

type VelmBridge = CodeBotDesktopApi["velm"];

const TOKEN = /^[\x21-\x7e]{16,512}$/u;
const MAX_TITLE = 1_000;
const GPU_PROBE_LIMIT_MS = 5_000;
const LOOPBACK_HOSTS = new Set(["127.0.0.1", "localhost", "[::1]"]);
const VELM_STAGE_SCRIPT = "embed.js";
const JAVASCRIPT_TYPE = /\b(?:text|application)\/(?:x-)?javascript\b/iu;

function readVelmHostStatus(status: VelmStatus): VelmHostStatus {
  switch (status.state) {
    case "disabled":
    case "stopped":
      return { state: status.state };
    case "starting":
      return { state: "starting" };
    case "running":
      return { state: "running", generation: status.generation };
    case "failed":
      return { state: "failed", message: status.message.length > 0 ? status.message : null };
  }
}

function loopbackOrigin(value: string): string | null {
  try {
    const url = new URL(value);
    if (url.protocol !== "http:" || !LOOPBACK_HOSTS.has(url.hostname)) return null;
    if (url.username || url.password) return null;
    return url.origin;
  } catch {
    return null;
  }
}

function readVelmConnection(info: VelmConnectInfo): VelmLiveConnection {
  const apiBase = loopbackOrigin(info.url);
  if (apiBase === null) throw new Error("velm:connect-info answered with an address that is not this computer.");
  if (!TOKEN.test(info.token)) throw new Error("velm:connect-info answered without a usable key.");
  return { apiBase, token: info.token, generation: info.generation };
}

function readBoard(board: VelmOpenedBoard): VelmBoard {
  return { id: board.id, title: board.title.slice(0, MAX_TITLE) };
}

export function velmHost(bridge: VelmBridge | undefined): VelmHost | null {
  if (!bridge) return null;
  return {
    status: () => bridge.status().then(readVelmHostStatus),
    connect: () => bridge.connectInfo().then(readVelmConnection),
    restart: () => bridge.restart().then(readVelmHostStatus),
    onStatus: (listener) => bridge.onChanged((status) => listener(readVelmHostStatus(status))),
    openBoard: (id) => bridge.openBoard({ id }).then(readBoard),
    newBoard: (title) => bridge.newBoard(title === null ? {} : { title }).then(readBoard),
    onOpenRequest: (listener) => bridge.onOpenRequested((pending) => listener(pending.id)),
    takePendingOpen: () =>
      bridge.takePendingOpen().then(
        (pending) => pending?.id ?? null,
        () => null,
      ),
    onFlushRequest: (listener) => bridge.onFlushRequested((request) => listener(request.id)),
    flushDone: (id, unsaved) => bridge.flushDone({ id, unsaved }).then(() => undefined),
    ...(typeof bridge.saveFile === "function"
      ? {
          saveFile: (file: VelmHostFile) =>
            bridge.saveFile({ name: file.name, mime: file.mime, bytes: file.bytes }).then((answer) => answer.saved),
        }
      : {}),
  };
}

async function fetchStaged(file: string): Promise<Response | null> {
  try {
    const response = await fetch(new URL(velmStagePath(file), window.location.href), { cache: "no-store" });
    return response.ok ? response : null;
  } catch {
    return null;
  }
}

async function readsAsManifest(response: Response): Promise<boolean> {
  try {
    return isVelmStageManifest(await response.json());
  } catch {
    return false;
  }
}

async function readStage(): Promise<boolean> {
  const manifest = await fetchStaged(VELM_STAGE_MANIFEST);
  if (manifest && (await readsAsManifest(manifest))) return true;
  const script = await fetchStaged(VELM_STAGE_SCRIPT);
  return script !== null && JAVASCRIPT_TYPE.test(script.headers.get("content-type") ?? "");
}

function adapterWithin(gpu: GPU, limitMs: number): Promise<VelmGpuSupport> {
  return new Promise((resolve) => {
    const timer = window.setTimeout(() => resolve("unknown"), limitMs);
    gpu.requestAdapter().then(
      (adapter) => {
        window.clearTimeout(timer);
        resolve(adapter === null ? "no" : "yes");
      },
      () => {
        window.clearTimeout(timer);
        resolve("no");
      },
    );
  });
}

async function probeGpu(): Promise<VelmGpuSupport> {
  if (!window.isSecureContext || !("gpu" in navigator)) return "no";
  return adapterWithin(navigator.gpu, GPU_PROBE_LIMIT_MS);
}

export function velmPort(): VelmPort {
  const api: CodeBotDesktopApi = window.codebot;
  return {
    host: velmHost(api.velm),
    openUrl: (url) => api.openUrl(url),
    readStage,
    probeGpu,
    showError: (title, detail) => {
      actionToast.error(title, detail === null ? undefined : { description: detail });
    },
  };
}
