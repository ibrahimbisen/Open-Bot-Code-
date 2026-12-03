import { createSignal } from "solid-js";
import { z } from "zod";
import type { ModelRuntime } from "./model-confirm-state";

const STORAGE_KEY = "codebot:confirmed-models:v1";
const LIMIT = 1_000;
const schema = z.array(z.string()).catch([]);
let session: string[] = [];
const [confirmVersion, setConfirmVersion] = createSignal(0);

export function confirmStateChanged(): void {
  setConfirmVersion((version) => version + 1);
}

function confirmationKey(serverId: string, agentId: string, runtime: ModelRuntime): string {
  return JSON.stringify([serverId, agentId, runtime.provider, runtime.model]);
}

function stored(): string[] {
  try {
    return schema.parse(JSON.parse(window.localStorage.getItem(STORAGE_KEY) ?? "[]"));
  } catch {
    return [];
  }
}

export function modelConfirmed(serverId: string, agentId: string, runtime: ModelRuntime): boolean {
  confirmVersion();
  const key = confirmationKey(serverId, agentId, runtime);
  return session.includes(key) || stored().includes(key);
}

export function rememberModelConfirmed(serverId: string, agentId: string, runtime: ModelRuntime): void {
  const key = confirmationKey(serverId, agentId, runtime);
  session = [...session.filter((other) => other !== key), key].slice(-LIMIT);
  confirmStateChanged();
  try {
    const next = [...stored().filter((other) => other !== key), key].slice(-LIMIT);
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    return;
  }
}
