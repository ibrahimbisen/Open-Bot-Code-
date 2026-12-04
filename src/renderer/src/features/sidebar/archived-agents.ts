import { createSignal } from "solid-js";
import { z } from "zod";

const archivedAgentsSchema = z.array(z.string());
const NO_AGENTS: ReadonlySet<string> = new Set();
const archivedByServer = new Map<string, ReadonlySet<string>>();
const [archivedRevision, setArchivedRevision] = createSignal(0);

function archivedStorageKey(serverId: string): string {
  return `codebot:archived-agents:${serverId}`;
}

function readArchivedAgentIds(serverId: string): ReadonlySet<string> {
  try {
    const parsed = archivedAgentsSchema.safeParse(
      JSON.parse(window.localStorage.getItem(archivedStorageKey(serverId)) ?? "[]"),
    );
    return parsed.success && parsed.data.length > 0 ? new Set(parsed.data) : NO_AGENTS;
  } catch {
    return NO_AGENTS;
  }
}

export function archivedAgentIds(serverId: string): ReadonlySet<string> {
  archivedRevision();
  const known = archivedByServer.get(serverId);
  if (known) return known;
  const read = readArchivedAgentIds(serverId);
  archivedByServer.set(serverId, read);
  return read;
}

export function setAgentArchived(serverId: string, agentId: string, archived: boolean): void {
  const next = new Set(archivedAgentIds(serverId));
  if (archived) next.add(agentId);
  else next.delete(agentId);
  archivedByServer.set(serverId, next);
  setArchivedRevision((revision) => revision + 1);
  try {
    window.localStorage.setItem(archivedStorageKey(serverId), JSON.stringify([...next]));
  } catch {}
}

function readStorageIntoArchived(event: StorageEvent): void {
  if (event.key !== null && !event.key.startsWith(archivedStorageKey(""))) return;
  archivedByServer.clear();
  setArchivedRevision((revision) => revision + 1);
}

if (typeof window !== "undefined") {
  window.addEventListener("storage", readStorageIntoArchived);
  import.meta.hot?.dispose(() => {
    window.removeEventListener("storage", readStorageIntoArchived);
  });
}
