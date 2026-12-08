import type { LivePage, LivePageBounds, LivePageState } from "@codebot/contracts/ipc";
import { Button, dialogShown, ErrorReference, RefreshCw, Spinner, TriangleAlert, UserRoundPlus } from "@codebot/ui";
import { PageHeader } from "@codebot/ui/features/window/PageHeader";
import { useText } from "@codebot/ui/text";
import { errorReference } from "@codebot/user-errors";
import type { JSX } from "@solidjs/web";
import { createEffect, createMemo, createSignal, createStore, onSettled, Show, untrack } from "solid-js";
import { actionToast } from "../../action-toast";
import { useNavigation } from "../../navigation";
import { quitShortcutHintShown } from "../../quit-shortcut-hint";
import { useRemoteDesktop } from "../remote-desktop/remote-desktop-context";
import { LivePageShare } from "./LivePageShare";
import { type LivePagePlacementTracker, trackLivePagePlacement } from "./live-page-placement";
import { livePagesPort } from "./live-pages-port";
import {
  LIVE_PAGE_PHASE_BLOCK,
  LIVE_PAGE_PHASE_LABEL,
  LIVE_PAGE_PHASE_TONE,
  livePageHasContent,
} from "./live-pages-view";

interface LivePageViewState {
  page: LivePageState | null;
  failed: boolean;
  error: unknown;
  drawn: boolean;
}

export function LivePageView(props: {
  page: LivePage;
  onBack: () => void;
  onSignIn: (button: HTMLElement) => void;
}): JSX.Element {
  const { t, errorMessage } = useText();
  const { globalSearchOpen } = useNavigation();
  const { remoteDesktopWorkspaceVisible } = useRemoteDesktop();
  const path = untrack(() => props.page.path);
  const port = livePagesPort().livePages;
  const [state, setState] = createStore<LivePageViewState>({ page: null, failed: false, error: null, drawn: false });
  const [sharing, setSharing] = createSignal(false);
  const [reloading, setReloading] = createSignal(false);
  let surface: HTMLDivElement | undefined;
  let tracker: LivePagePlacementTracker | undefined;
  let attempt = 0;
  let changes = 0;
  let disposed = false;

  const phase = () => state.page?.phase ?? "loading";
  const name = () => state.page?.name || props.page.name;
  const blocked = createMemo(() => {
    if (state.failed) return true;
    const block = LIVE_PAGE_PHASE_BLOCK[phase()];
    return block === "always" || (block === "empty" && !state.drawn);
  });
  const uncovered = createMemo(
    () =>
      !blocked() &&
      !sharing() &&
      !dialogShown() &&
      !globalSearchOpen() &&
      !quitShortcutHintShown() &&
      !remoteDesktopWorkspaceVisible(),
  );

  function show(next: LivePageState): void {
    setState((draft) => {
      draft.page = next;
      draft.failed = false;
      draft.error = null;
      if (livePageHasContent(next.phase)) draft.drawn = true;
      else if (next.phase === "crashed") draft.drawn = false;
    });
  }

  async function open(): Promise<void> {
    const current = ++attempt;
    const seen = changes;
    setState((draft) => {
      draft.page = null;
      draft.failed = false;
      draft.error = null;
      draft.drawn = false;
    });
    try {
      const opened = await port.open({ path });
      if (disposed || current !== attempt) return;
      if (changes === seen) show(opened);
      tracker?.resend();
    } catch (error) {
      if (disposed || current !== attempt) return;
      setState((draft) => {
        draft.failed = true;
        draft.error = error;
      });
    }
  }

  async function reload(): Promise<void> {
    if (state.failed) {
      await open();
      return;
    }
    setReloading(true);
    try {
      await port.reload();
      tracker?.resend();
    } catch (error) {
      if (!disposed) actionToast.error(errorMessage(error, t("livePages.reloadFailed")));
    }
    setReloading(false);
  }

  onSettled(() => {
    const stopChanges = port.onChanged((next) => {
      if (next.path !== path) return;
      changes += 1;
      show(next);
    });
    const place = (bounds: LivePageBounds | null) => {
      port.place({ bounds }).catch(() => undefined);
    };
    if (surface) tracker = trackLivePagePlacement(surface, place);
    tracker?.setShown(untrack(uncovered));
    void open();
    return () => {
      disposed = true;
      stopChanges();
      tracker?.stop();
      port.close().catch(() => undefined);
    };
  });

  createEffect(uncovered, (shown) => tracker?.setShown(shown));

  return (
    <section class="live-pages" aria-label={name()}>
      <PageHeader title={name()} onBack={props.onBack}>
        <div class="live-page-tools">
          <span
            class="live-page-status"
            role="status"
            data-tone={state.failed ? "danger" : LIVE_PAGE_PHASE_TONE[phase()]}
          >
            {t(LIVE_PAGE_PHASE_LABEL[state.failed ? "failed" : phase()])}
          </span>
          <Button
            variant="ghost"
            size="icon-sm"
            title={t("livePages.reload")}
            aria-label={t("livePages.reload")}
            loading={reloading()}
            onClick={() => void reload()}
          >
            <RefreshCw aria-hidden="true" />
          </Button>
          <Button variant="ghost" size="sm" onClick={() => setSharing(true)}>
            <UserRoundPlus aria-hidden="true" />
            {t("livePages.share.action")}
          </Button>
        </div>
      </PageHeader>
      <div class="live-page-surface" ref={(element) => (surface = element)}>
        <Show when={phase() === "loading" && !state.failed}>
          <Spinner label={t("livePages.phase.loading")} />
        </Show>
        <Show when={blocked()}>
          <div class="file-list-message" role="alert">
            <TriangleAlert class="file-list-message-icon" aria-hidden="true" />
            <p class="file-list-message-title">{t(LIVE_PAGE_PHASE_LABEL[state.failed ? "failed" : phase()])}</p>
            <Show when={state.failed}>
              <p class="file-list-message-description">{errorMessage(state.error, t("livePages.openFailed"))}</p>
              <ErrorReference reference={errorReference(state.error)} />
            </Show>
            <Show
              when={phase() === "signed-out" && !state.failed}
              fallback={
                <Button size="sm" variant="secondary" loading={reloading()} onClick={() => void reload()}>
                  {t("common.tryAgain")}
                </Button>
              }
            >
              <Button size="sm" onClick={(event) => props.onSignIn(event.currentTarget)}>
                {t("livePages.openSettings")}
              </Button>
            </Show>
          </div>
        </Show>
      </div>
      <Show when={sharing()}>
        <LivePageShare page={props.page} open onOpenChange={setSharing} />
      </Show>
    </section>
  );
}
