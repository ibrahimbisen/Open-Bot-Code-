import type { CodeBotDesktopApi, LivePage, LivePageState } from "@codebot/contracts/ipc";

const HOUR = 3_600_000;
const LOAD_MS = 400;
const ME = { id: "alex", name: "Alex" };
const OTHERS = [
  { id: "maya", name: "Maya Lindqvist" },
  { id: "jonas", name: "Jonas Weber" },
] as const;
const NAMES = [
  "Sprint board",
  "Travel plan",
  "Release checklist",
  "Team notes",
  "Budget overview",
  "Reading list",
  "Support metrics",
  "Workshop agenda",
] as const;

export interface MockLivePagesOptions {
  count?: number;
  complete?: boolean;
}

function mockPages(count: number): LivePage[] {
  const now = Date.now();
  return Array.from({ length: count }, (_, index) => {
    const mine = index % 3 !== 2;
    const owner = mine ? ME : OTHERS[index % 2 === 0 ? 0 : 1];
    const name = NAMES[index % NAMES.length] ?? NAMES[0];
    const round = Math.floor(index / NAMES.length);
    const title = round === 0 ? name : `${name} ${round + 1}`;
    return {
      path: `/Live pages/${title}.html`,
      fileId: String(1000 + index),
      name: title,
      ownerId: owner.id,
      ownerName: owner.name,
      mine,
      canEdit: mine || index % 4 !== 1,
      modifiedAt: now - index * 7 * HOUR,
    };
  });
}

export function createMockLivePages(options: MockLivePagesOptions = {}): CodeBotDesktopApi["livePages"] {
  const pages = mockPages(options.count ?? 24);
  const listeners = new Set<(state: LivePageState) => void>();
  let opened: LivePageState | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const settle = () => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      if (!opened) return;
      opened = { ...opened, kind: "app", phase: opened.canEdit ? "live" : "read-only" };
      for (const listener of listeners) listener({ ...opened });
    }, LOAD_MS);
  };
  return {
    list: async () => ({ pages: pages.map((page) => ({ ...page })), complete: options.complete ?? true }),
    open: async ({ path }) => {
      const page = pages.find((candidate) => candidate.path === path);
      opened = {
        path,
        name: page?.name ?? path,
        kind: null,
        phase: page ? "loading" : "missing",
        canEdit: page?.canEdit ?? false,
      };
      if (page) settle();
      return { ...opened };
    },
    close: async () => {
      clearTimeout(timer);
      opened = null;
    },
    reload: async () => {
      if (!opened) return;
      opened = { ...opened, kind: null, phase: "loading" };
      for (const listener of listeners) listener({ ...opened });
      settle();
    },
    place: async () => undefined,
    onChanged: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}
