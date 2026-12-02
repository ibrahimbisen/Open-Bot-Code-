import type { LivePage, LivePagePerson, LivePageShare as LivePageShareEntry } from "@codebot/contracts/ipc";
import { LivePageShareDialog } from "@codebot/ui/features/live-pages/LivePageShareDialog";
import { useText } from "@codebot/ui/text";
import { createEffect, createMemo, createStore } from "solid-js";
import { livePageSharesPort } from "./live-page-shares-port";

const SEARCH_DELAY_MS = 300;
const MIN_QUERY_LENGTH = 2;

interface SharingState {
  shares: LivePageShareEntry[] | null;
  loadProblem: string | null;
  busy: boolean;
  actionProblem: string | null;
  query: string;
  people: LivePagePerson[] | null;
  searching: boolean;
  searchProblem: string | null;
}

function emptyState(): SharingState {
  return {
    shares: null,
    loadProblem: null,
    busy: false,
    actionProblem: null,
    query: "",
    people: null,
    searching: false,
    searchProblem: null,
  };
}

export interface LivePageShareProps {
  page: LivePage;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function LivePageShare(props: LivePageShareProps) {
  const { t, errorMessage } = useText();
  const [state, setState] = createStore<SharingState>(emptyState());
  let session = 0;
  let search = 0;
  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  let changing = false;
  const openPath = createMemo(() => (props.open ? props.page.path : null));

  function stopSearch(): void {
    search += 1;
    clearTimeout(searchTimer);
  }

  createEffect(
    () => openPath(),
    (path) => {
      session += 1;
      changing = false;
      setState(emptyState);
      if (path !== null) void load(path);
      return () => {
        session += 1;
        stopSearch();
      };
    },
  );

  async function load(path: string): Promise<void> {
    const current = session;
    setState((draft) => {
      draft.loadProblem = null;
    });
    try {
      const shares = await livePageSharesPort().list({ path });
      if (session !== current) return;
      setState((draft) => {
        draft.shares = shares;
      });
    } catch (error) {
      if (session !== current) return;
      const problem = errorMessage(error, t("livePages.share.loadFailed"));
      setState((draft) => {
        draft.loadProblem = problem;
      });
    }
  }

  async function findPeople(path: string, query: string): Promise<void> {
    const current = search;
    try {
      const people = await livePageSharesPort().people({ path, query });
      if (search !== current) return;
      setState((draft) => {
        draft.people = people;
        draft.searching = false;
      });
    } catch (error) {
      if (search !== current) return;
      const problem = errorMessage(error, t("livePages.share.searchFailed"));
      setState((draft) => {
        draft.searchProblem = problem;
        draft.searching = false;
      });
    }
  }

  function setQuery(query: string): void {
    const path = openPath();
    const wanted = query.trim();
    const searching = path !== null && wanted.length >= MIN_QUERY_LENGTH;
    stopSearch();
    setState((draft) => {
      draft.query = query;
      draft.people = null;
      draft.searching = searching;
      draft.searchProblem = null;
    });
    if (searching) searchTimer = setTimeout(() => void findPeople(path, wanted), SEARCH_DELAY_MS);
  }

  async function applyChange(
    change: (path: string) => Promise<LivePageShareEntry[]>,
    nextQuery: () => string,
  ): Promise<boolean> {
    const path = openPath();
    if (path === null || changing) return false;
    const current = session;
    changing = true;
    setState((draft) => {
      draft.busy = true;
      draft.actionProblem = null;
    });
    try {
      const shares = await change(path);
      if (session !== current) return false;
      setState((draft) => {
        draft.shares = shares;
      });
      setQuery(nextQuery());
      return true;
    } catch (error) {
      if (session !== current) return false;
      const problem = errorMessage(error, t("livePages.share.actionFailed"));
      setState((draft) => {
        draft.actionProblem = problem;
      });
      await load(path);
      return false;
    } finally {
      if (session === current) {
        changing = false;
        setState((draft) => {
          draft.busy = false;
        });
      }
    }
  }

  function retry(): void {
    const path = openPath();
    if (path !== null) void load(path);
  }

  return (
    <LivePageShareDialog
      open={props.open}
      onOpenChange={props.onOpenChange}
      name={props.page.name}
      otherOwner={props.page.mine ? null : props.page.ownerName || props.page.ownerId}
      shares={state.shares}
      loadProblem={state.loadProblem}
      busy={state.busy}
      actionProblem={state.actionProblem}
      query={state.query}
      people={state.people}
      searching={state.searching}
      searchProblem={state.searchProblem}
      onRetry={retry}
      onQueryChange={setQuery}
      onAdd={({ target, id }, canEdit) =>
        applyChange(
          (path) => livePageSharesPort().add({ path, target, id, canEdit }),
          () => "",
        )
      }
      onChange={({ id }, canEdit) =>
        applyChange(
          (path) => livePageSharesPort().change({ path, shareId: id, canEdit }),
          () => state.query,
        )
      }
      onRemove={({ id }) =>
        applyChange(
          (path) => livePageSharesPort().remove({ path, shareId: id }),
          () => state.query,
        )
      }
    />
  );
}
