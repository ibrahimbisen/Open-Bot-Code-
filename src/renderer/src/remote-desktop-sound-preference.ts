import { createSignal } from "solid-js";

const REMOTE_DESKTOP_SOUND_STORAGE_KEY = "codebot:remote-desktop-sound";

function readRemoteDesktopSound(): boolean {
  try {
    return window.localStorage.getItem(REMOTE_DESKTOP_SOUND_STORAGE_KEY) !== "off";
  } catch {
    return true;
  }
}

const [remoteDesktopSound, setRemoteDesktopSoundOn] = createSignal(
  typeof window === "undefined" ? true : readRemoteDesktopSound(),
);

function readStorageIntoSignal(event: StorageEvent): void {
  if (event.key !== null && event.key !== REMOTE_DESKTOP_SOUND_STORAGE_KEY) return;
  setRemoteDesktopSoundOn(readRemoteDesktopSound());
}

if (typeof window !== "undefined") {
  window.addEventListener("storage", readStorageIntoSignal);
  import.meta.hot?.dispose(() => {
    window.removeEventListener("storage", readStorageIntoSignal);
  });
}

export function useRemoteDesktopSound(): () => boolean {
  return remoteDesktopSound;
}

export function setRemoteDesktopSound(on: boolean): void {
  try {
    if (on) window.localStorage.removeItem(REMOTE_DESKTOP_SOUND_STORAGE_KEY);
    else window.localStorage.setItem(REMOTE_DESKTOP_SOUND_STORAGE_KEY, "off");
  } catch {}
  setRemoteDesktopSoundOn(on);
}
