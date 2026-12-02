import type { LivePage } from "@codebot/contracts/ipc";
import {
  AppWindow,
  Badge,
  Button,
  ErrorReference,
  IconButton,
  RefreshCw,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  Skeleton,
  TriangleAlert,
  UserRoundPlus,
} from "@codebot/ui";
import { createListVirtualizer } from "@codebot/ui/components/createListVirtualizer";
import { FileSearch } from "@codebot/ui/features/files/FileList";
import { PageHeader } from "@codebot/ui/features/window/PageHeader";
import { useText } from "@codebot/ui/text";
import { errorReference } from "@codebot/user-errors";
import type { JSX } from "@solidjs/web";
import { createEffect, createMemo, createSignal, For, Match, onSettled, Show, Switch, untrack } from "solid-js";
import { createPageHeaderFrame } from "../window/page-header-frame";
import { LivePageShare } from "./LivePageShare";
import type { LivePagesController } from "./live-pages-controller";
import {
  filterLivePages,
  LIVE_PAGE_FILTER_LABEL,
  LIVE_PAGE_FILTERS,
  LIVE_PAGE_SORT_LABEL,
  LIVE_PAGE_SORTS,
  type LivePageQuery,
  type LivePageSort,
  livePageTime,
  searchLivePages,
  sortLivePages,
} from "./live-pages-view";

const ROW_HEIGHT = 52;
const OVERSCAN = 10;
const CLOCK_MS = 60_000;
const LOADING_ROWS = [0, 1, 2, 3, 4, 5];

export interface LivePagesListProps {
  pages: LivePagesController;
  query: LivePageQuery;
  onQueryChange: (change: Partial<LivePageQuery>) => void;
  activePath: string | null;
  onActivePathChange: (path: string | null) => void;
  onOpen: (page: LivePage) => void;
  onSignIn: (button: HTMLElement) => void;
  onClose: () => void;
}

export function LivePagesList(props: LivePagesListProps): JSX.Element {
  const { t, errorMessage } = useText();
  const headerFrame = createPageHeaderFrame();
  const state = () => props.pages.state;
  const signedIn = () => state().account === "signed-in";
  const [sharing, setSharing] = createSignal<LivePage | null>(null);
  const all = () => props.pages.list()?.pages ?? [];

  function closeShare(): void {
    setSharing(null);
    props.pages.refresh();
  }

  return (
    <section class="live-pages" aria-label={t("livePages.title")}>
      <PageHeader title={t("livePages.title")} onBack={props.onClose} frame={headerFrame()}>
        <Show when={signedIn()}>
          <IconButton
            variant="ghost"
            label={t("livePages.refresh")}
            loading={state().refreshing}
            onClick={() => props.pages.refresh()}
          >
            <RefreshCw aria-hidden="true" />
          </IconButton>
        </Show>
      </PageHeader>
      <div class="live-pages-body">
        <Switch>
          <Match when={state().accountFailed}>
            <Message tone="danger" title={t("cloudSync.loadFailed")}>
              <Button size="sm" variant="secondary" onClick={() => props.pages.readAccount()}>
                {t("common.tryAgain")}
              </Button>
            </Message>
          </Match>
          <Match when={state().account !== null && !signedIn()}>
            <SignInMessage account={state().account} onSignIn={props.onSignIn} />
          </Match>
          <Match when={state().phase === "error"}>
            <Message
              tone="danger"
              title={t("livePages.loadFailed")}
              description={errorMessage(state().error, t("livePages.loadFailedDetail"))}
            >
              <ErrorReference reference={errorReference(state().error)} />
              <Button size="sm" variant="secondary" onClick={() => props.pages.retry()}>
                {t("common.tryAgain")}
              </Button>
            </Message>
          </Match>
          <Match when={state().phase === "loading"}>
            <div class="live-pages-loading" role="status" aria-busy="true" aria-label={t("livePages.loading")}>
              <For each={LOADING_ROWS}>{() => <Skeleton class="live-pages-skeleton" />}</For>
            </div>
          </Match>
          <Match when={all().length === 0}>
            <IncompleteNotice pages={props.pages} />
            <Message title={t("livePages.empty")} description={t("livePages.emptyDetail")} />
          </Match>
          <Match when={all().length > 0}>
            <LivePagesResults {...props} all={all()} onShare={setSharing} />
          </Match>
        </Switch>
      </div>
      <Show when={sharing()} keyed>
        {(page) => (
          <LivePageShare
            page={page}
            open
            onOpenChange={(open) => {
              if (!open) closeShare();
            }}
          />
        )}
      </Show>
    </section>
  );
}

function Message(props: {
  title: string;
  description?: string | undefined;
  tone?: "danger" | undefined;
  children?: JSX.Element;
}): JSX.Element {
  return (
    <div class="file-list-message" role={props.tone === "danger" ? "alert" : "status"}>
      <Show when={props.tone === "danger"}>
        <TriangleAlert class="file-list-message-icon" aria-hidden="true" />
      </Show>
      <p class="file-list-message-title">{props.title}</p>
      <Show when={props.description}>
        <p class="file-list-message-description">{props.description}</p>
      </Show>
      {props.children}
    </div>
  );
}

function SignInMessage(props: {
  account: LivePagesController["state"]["account"];
  onSignIn: (button: HTMLElement) => void;
}): JSX.Element {
  const { t } = useText();
  const description = () => {
    if (props.account === "expired") return t("cloudSync.account.expired");
    return props.account === "pending" ? t("cloudSync.account.waiting") : t("livePages.signedOutDetail");
  };
  return (
    <Message
      title={props.account === "expired" ? t("livePages.expired") : t("livePages.signedOut")}
      description={description()}
    >
      <Button size="sm" onClick={(event) => props.onSignIn(event.currentTarget)}>
        {t("livePages.openSettings")}
      </Button>
    </Message>
  );
}

function IncompleteNotice(props: { pages: LivePagesController }): JSX.Element {
  const { t } = useText();
  return (
    <Show when={props.pages.list()?.complete === false}>
      <p class="live-pages-notice" role="status">
        <TriangleAlert aria-hidden="true" />
        <span>{t("livePages.incomplete")}</span>
      </p>
    </Show>
  );
}

function LivePagesResults(
  props: LivePagesListProps & { all: readonly LivePage[]; onShare: (page: LivePage) => void },
): JSX.Element {
  const { t, format, locale } = useText();
  const [now, setNow] = createSignal(Date.now());
  onSettled(() => {
    const clock = window.setInterval(() => setNow(Date.now()), CLOCK_MS);
    return () => window.clearInterval(clock);
  });

  const search = createMemo(() => props.query.search);
  const filter = createMemo(() => props.query.filter);
  const sort = createMemo(() => props.query.sort);
  const found = createMemo(() => searchLivePages(props.all, search(), locale()));
  const counts = createMemo(() => {
    const mine = found().reduce((count, page) => count + (page.mine ? 1 : 0), 0);
    return { all: found().length, mine, shared: found().length - mine };
  });
  const rows = createMemo(() => sortLivePages(filterLivePages(found(), filter()), sort(), locale()));
  const indexByPath = createMemo(() => new Map(rows().map((page, index) => [page.path, index])));
  const activeIndex = createMemo(() => {
    if (rows().length === 0) return -1;
    return (props.activePath === null ? undefined : indexByPath().get(props.activePath)) ?? 0;
  });

  let scroller: HTMLDivElement | undefined;
  const virtualizer = createListVirtualizer({
    rows: createMemo(() => rows().map((page) => ({ key: page.path, size: ROW_HEIGHT }))),
    getScrollElement: () => scroller,
    scrollMargin: () => 0,
    pinnedIndex: activeIndex,
    overscan: OVERSCAN,
  });

  const focusRow = (path: string) =>
    requestAnimationFrame(() => {
      const button = scroller?.querySelector<HTMLElement>(`[data-live-page="${CSS.escape(path)}"]`);
      button?.focus({ preventScroll: true });
    });

  function moveTo(index: number): void {
    const list = untrack(rows);
    const next = Math.min(list.length - 1, Math.max(0, index));
    const page = list[next];
    if (!page) return;
    props.onActivePathChange(page.path);
    queueMicrotask(() => virtualizer.reveal(next, next));
    focusRow(page.path);
  }

  function onRowKeyDown(event: KeyboardEvent, index: number): void {
    if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
    const page = Math.max(1, Math.floor((scroller?.clientHeight ?? ROW_HEIGHT) / ROW_HEIGHT) - 1);
    const targets: Record<string, number> = {
      ArrowDown: index + 1,
      ArrowUp: index - 1,
      Home: 0,
      End: untrack(rows).length - 1,
      PageDown: index + page,
      PageUp: index - page,
    };
    const target = targets[event.key];
    if (target === undefined) return;
    event.preventDefault();
    moveTo(target);
  }

  onSettled(() => {
    const path = untrack(() => props.activePath);
    const index = path === null ? undefined : untrack(indexByPath).get(path);
    if (path === null || index === undefined) return;
    queueMicrotask(() => virtualizer.reveal(index, index));
    focusRow(path);
  });

  createEffect(
    () => [search(), filter(), sort()] as const,
    () => {
      if (scroller) scroller.scrollTop = 0;
    },
    { defer: true },
  );

  return (
    <>
      <div class="live-pages-toolbar">
        <FileSearch
          class="live-pages-search"
          label={t("livePages.search")}
          value={props.query.search}
          onChange={(value) => props.onQueryChange({ search: value })}
        />
        <fieldset class="file-list-filters" aria-label={t("livePages.filter.label")}>
          <For each={LIVE_PAGE_FILTERS}>
            {(name) => (
              <Button
                type="button"
                size="xs"
                variant="ghost"
                class="file-list-filter"
                aria-pressed={props.query.filter === name ? "true" : "false"}
                data-cuelume-tap="select"
                onClick={() => props.onQueryChange({ filter: name })}
              >
                {t(LIVE_PAGE_FILTER_LABEL[name])}
                <span class="file-list-filter-count">{format.number(counts()[name])}</span>
              </Button>
            )}
          </For>
        </fieldset>
        <Select<LivePageSort>
          options={[...LIVE_PAGE_SORTS]}
          value={props.query.sort}
          onChange={(value) => {
            if (value) props.onQueryChange({ sort: value });
          }}
          itemComponent={(itemProps) => (
            <SelectItem item={itemProps.item}>{t(LIVE_PAGE_SORT_LABEL[itemProps.item.rawValue])}</SelectItem>
          )}
        >
          <SelectTrigger size="sm" class="live-pages-sort" aria-label={t("livePages.sort.label")}>
            <SelectValue<LivePageSort>>
              {(selection) => t(LIVE_PAGE_SORT_LABEL[selection.selectedOption()])}
            </SelectValue>
          </SelectTrigger>
          <SelectContent />
        </Select>
      </div>
      <IncompleteNotice pages={props.pages} />
      <p class="sr-only" role="status">
        {t("livePages.count", { count: rows().length })}
      </p>
      <Show when={rows().length === 0}>
        <Message title={t("livePages.noMatches")}>
          <Button size="sm" variant="secondary" onClick={() => props.onQueryChange({ search: "", filter: "all" })}>
            {t("livePages.clearFilters")}
          </Button>
        </Message>
      </Show>
      <div class="live-pages-scroll" hidden={rows().length === 0} ref={(element) => (scroller = element)}>
        <ul
          class="live-pages-rows"
          aria-label={t("livePages.title")}
          style={{ height: `${virtualizer.totalSize()}px` }}
        >
          <For each={virtualizer.items()} keyed={(item) => item.key}>
            {(item) => {
              const index = () => indexByPath().get(String(item().key)) ?? -1;
              return (
                <Show when={rows()[index()]}>
                  {(page) => (
                    <LivePageRow
                      page={page()}
                      position={index()}
                      total={rows().length}
                      top={item().start}
                      active={index() === activeIndex()}
                      time={livePageTime(page(), now(), locale(), format)}
                      onFocus={() => props.onActivePathChange(page().path)}
                      onKeyDown={(event) => onRowKeyDown(event, index())}
                      onOpen={() => props.onOpen(page())}
                      onShare={() => props.onShare(page())}
                    />
                  )}
                </Show>
              );
            }}
          </For>
        </ul>
      </div>
    </>
  );
}

function LivePageRow(props: {
  page: LivePage;
  position: number;
  total: number;
  top: number;
  active: boolean;
  time: string;
  onFocus: () => void;
  onKeyDown: (event: KeyboardEvent) => void;
  onOpen: () => void;
  onShare: () => void;
}): JSX.Element {
  const { t } = useText();
  const tabindex = () => (props.active ? 0 : -1);
  const meta = () =>
    [props.page.mine ? "" : t("livePages.sharedBy", { name: props.page.ownerName }), props.time].filter(Boolean);
  return (
    <li
      class="live-pages-row"
      aria-setsize={props.total}
      aria-posinset={props.position + 1}
      style={{ top: `${props.top}px` }}
    >
      <Button
        type="button"
        variant="ghost"
        class="live-pages-row-main"
        data-live-page={props.page.path}
        data-cuelume-tap="navigate"
        tabindex={tabindex()}
        onFocus={() => props.onFocus()}
        onKeyDown={(event: KeyboardEvent) => props.onKeyDown(event)}
        onClick={() => props.onOpen()}
      >
        <span class="live-pages-row-icon" aria-hidden="true">
          <AppWindow />
        </span>
        <span class="file-row-copy">
          <span class="file-row-name" title={props.page.name}>
            {props.page.name}
          </span>
          <span class="file-row-meta">
            <For each={meta()}>
              {(part, index) => (
                <>
                  <Show when={index() > 0}>
                    <span aria-hidden="true"> · </span>
                  </Show>
                  <span class="file-row-meta-part">{part}</span>
                </>
              )}
            </For>
          </span>
        </span>
        <Show when={!props.page.canEdit}>
          <Badge variant="outline">{t("livePages.readOnly")}</Badge>
        </Show>
      </Button>
      <Button
        type="button"
        variant="ghost"
        size="sm"
        tabindex={tabindex()}
        aria-label={t("livePages.sharePage", { name: props.page.name })}
        onFocus={() => props.onFocus()}
        onKeyDown={(event: KeyboardEvent) => props.onKeyDown(event)}
        onClick={() => props.onShare()}
      >
        <UserRoundPlus aria-hidden="true" />
        {t("livePages.share.action")}
      </Button>
    </li>
  );
}
