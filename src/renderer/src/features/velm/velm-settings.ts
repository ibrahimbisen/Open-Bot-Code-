import { createSignal } from "solid-js";
import type { VelmSettingKey, VelmSettings } from "./velm-embed-protocol";

export type VelmSettingsPhase = "idle" | "starting" | "ready" | "unavailable";

export interface VelmSettingsLink {
  readonly set: (key: VelmSettingKey, value: boolean) => boolean;
  readonly refresh: () => boolean;
}

const [settings, setSettings] = createSignal<VelmSettings | null>(null);
const [phase, setPhase] = createSignal<VelmSettingsPhase>("idle");
const [pending, setPending] = createSignal<Readonly<Partial<Record<VelmSettingKey, boolean>>>>({});
const [startRequested, setStartRequested] = createSignal(false);
let link: VelmSettingsLink | null = null;

export function velmHasFocus(): boolean {
  const active = document.activeElement;
  return active instanceof HTMLIFrameElement && active.classList.contains("velm-frame") && !active.inert;
}

export function velmSettings(): VelmSettings | null {
  return settings();
}

export function velmSettingsPhase(): VelmSettingsPhase {
  return phase();
}

export function velmSettingValue(key: VelmSettingKey): boolean | undefined {
  const asked = pending()[key];
  return asked ?? settings()?.values[key];
}

export function velmSettingPending(key: VelmSettingKey): boolean {
  return pending()[key] !== undefined;
}

export function changeVelmSetting(key: VelmSettingKey, value: boolean): boolean {
  if (!link?.set(key, value)) return false;
  setPending((current) => ({ ...current, [key]: value }));
  return true;
}

export function refreshVelmSettings(): void {
  link?.refresh();
}

export function velmStartRequested(): boolean {
  return startRequested();
}

export function requestVelmStart(): void {
  setStartRequested(true);
}

export function publishVelmSettings(next: VelmSettings): void {
  setSettings(next);
  setPending({});
}

export function publishVelmSettingsPhase(next: VelmSettingsPhase): void {
  setPhase(next);
  if (next !== "ready") setPending({});
}

export function provideVelmSettings(next: VelmSettingsLink): () => void {
  link = next;
  return () => {
    if (link !== next) return;
    link = null;
    setSettings(null);
    setPending({});
    setPhase("idle");
  };
}
