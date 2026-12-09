import { createSignal } from "solid-js";

const REMOTE_DESKTOP_COPY_STORAGE_KEY = "codebot:remote-desktop-copy";

let unsavedPreference: boolean | undefined;

export function readRemoteDesktopCopy(): boolean {
  if (unsavedPreference !== undefined) return unsavedPreference;
  try {
    return window.localStorage.getItem(REMOTE_DESKTOP_COPY_STORAGE_KEY) !== "false";
  } catch {
    return true;
  }
}

function writeRemoteDesktopCopy(enabled: boolean): void {
  try {
    window.localStorage.setItem(REMOTE_DESKTOP_COPY_STORAGE_KEY, String(enabled));
    unsavedPreference = undefined;
  } catch {
    unsavedPreference = enabled;
  }
}

const [remoteDesktopCopy, setRemoteDesktopCopySignal] = createSignal(readRemoteDesktopCopy());

function readStorageIntoSignal(event: StorageEvent): void {
  if (event.key !== null && event.key !== REMOTE_DESKTOP_COPY_STORAGE_KEY) return;
  setRemoteDesktopCopySignal(readRemoteDesktopCopy());
}

if (typeof window !== "undefined") {
  window.addEventListener("storage", readStorageIntoSignal);
  import.meta.hot?.dispose(() => {
    window.removeEventListener("storage", readStorageIntoSignal);
  });
}

export function useRemoteDesktopCopy(): () => boolean {
  return remoteDesktopCopy;
}

export function setRemoteDesktopCopy(enabled: boolean): void {
  writeRemoteDesktopCopy(enabled);
  setRemoteDesktopCopySignal(enabled);
}

export function writeRemoteCopyImageToClipboard(png: Blob): void {
  if (typeof ClipboardItem === "undefined") return;
  void navigator.clipboard?.write([new ClipboardItem({ "image/png": png })]).catch(() => undefined);
}

export function writeRemoteCopyToClipboard(text: string): void {
  void navigator.clipboard?.writeText(text).catch(() => undefined);
}
