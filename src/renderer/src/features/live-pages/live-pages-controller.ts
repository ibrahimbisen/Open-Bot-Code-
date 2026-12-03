import type { CloudSyncState, CloudSyncStatus, LivePagesList } from "@codebot/contracts/ipc";
import { createSignal, createStore, onSettled } from "solid-js";
import type { LivePagesPort } from "./live-pages-port";

const FOCUS_REFRESH_MS = 10_000;

interface LivePagesState {
  account: CloudSyncState | null;
  accountFailed: boolean;
  phase: "loading" | "ready" | "error";
  refreshing: boolean;
  error: unknown;
}

export interface LivePagesController {
  state: LivePagesState;
  list: () => LivePagesList | null;
  preview: LivePagesPort["livePages"]["preview"];
  readAccount: () => void;
  retry: () => void;
  refresh: () => void;
  refreshAfterFocus: () => void;
}

export function createLivePagesController(
  port: LivePagesPort,
  onRefreshFailed: (error: unknown) => void,
): LivePagesController {
  const [list, setList] = createSignal<LivePagesList | null>(null);
  const [state, setState] = createStore<LivePagesState>({
    account: null,
    accountFailed: false,
    phase: "loading",
    refreshing: false,
    error: null,
  });
  let account: CloudSyncState | null = null;
  let identity = "";
  let listed = false;
  let request = 0;
  let readAt = 0;
  let disposed = false;

  async function load(options: { reports: boolean }): Promise<void> {
    if (account !== "signed-in") return;
    const current = ++request;
    setState((draft) => {
      draft.refreshing = true;
      if (!listed) draft.phase = "loading";
    });
    try {
      const next = await port.livePages.list();
      if (current !== request || disposed) return;
      listed = true;
      readAt = Date.now();
      setList(next);
      setState((draft) => {
        draft.phase = "ready";
        draft.refreshing = false;
        draft.error = null;
      });
    } catch (error) {
      if (current !== request || disposed) return;
      setState((draft) => {
        draft.refreshing = false;
        if (listed) return;
        draft.phase = "error";
        draft.error = error;
      });
      if (listed && options.reports) onRefreshFailed(error);
    }
  }

  function applyAccount(status: CloudSyncStatus): void {
    const nextIdentity = `${status.state}\n${status.serverUrl ?? ""}\n${status.account ?? ""}`;
    if (nextIdentity === identity) return;
    identity = nextIdentity;
    account = status.state;
    request += 1;
    listed = false;
    setList(null);
    setState((draft) => {
      draft.account = status.state;
      draft.accountFailed = false;
      draft.phase = "loading";
      draft.refreshing = false;
      draft.error = null;
    });
    void load({ reports: false });
  }

  let accountRead = 0;
  function readAccount(): void {
    const current = ++accountRead;
    setState((draft) => {
      draft.accountFailed = false;
    });
    port.cloudSync.status().then(
      (status) => {
        if (current === accountRead && !disposed) applyAccount(status);
      },
      () => {
        if (current !== accountRead || disposed) return;
        setState((draft) => {
          draft.accountFailed = true;
        });
      },
    );
  }

  onSettled(() => {
    const stop = port.cloudSync.onChanged((status) => {
      accountRead += 1;
      applyAccount(status);
    });
    readAccount();
    return () => {
      disposed = true;
      stop();
    };
  });

  return {
    state,
    list,
    preview: (input) => port.livePages.preview(input),
    readAccount,
    retry: () => void load({ reports: false }),
    refresh: () => void load({ reports: true }),
    refreshAfterFocus: () => {
      if (Date.now() - readAt >= FOCUS_REFRESH_MS) void load({ reports: false });
    },
  };
}
