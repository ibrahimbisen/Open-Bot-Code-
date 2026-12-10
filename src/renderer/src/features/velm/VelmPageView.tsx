import type { AppTextKey } from "@codebot/i18n";
import {
  BookOpen,
  Button,
  buttonVariants,
  CircleAlert,
  Command,
  Cpu,
  DropdownMenu,
  Ellipsis,
  Hourglass,
  IconButton,
  Info,
  Keyboard,
  Monitor,
  Power,
  RefreshCw,
  Settings,
  Spinner,
  TriangleAlert,
} from "@codebot/ui";
import { PageHeader, type PageHeaderFrame } from "@codebot/ui/features/window/PageHeader";
import { useText } from "@codebot/ui/text";
import type { JSX } from "@solidjs/web";
import { createEffect, For, Match, onSettled, Show, Switch, untrack } from "solid-js";
import type { VelmHostCommand } from "./velm-embed-protocol";
import type { VelmCover, VelmFailure, VelmSessionView } from "./velm-session";

interface VelmPageViewProps {
  view: VelmSessionView;
  frame?: PageHeaderFrame | undefined;
  onBack: () => void;
  onRetry: () => void;
  onReload: () => void;
  onFrame: (frame: HTMLIFrameElement) => void;
  onFrameLoad: () => void;
  onHeading?: ((heading: HTMLHeadingElement) => void) | undefined;
  onCommand?: ((id: VelmHostCommand) => void) | undefined;
  onOpenSettings?: ((source: HTMLElement | null) => void) | undefined;
  onEndPresentation?: (() => void) | undefined;
}

const COMMAND_ITEMS = [
  { id: "CommandPalette", label: "velm.menu.commands", icon: Command },
  { id: "PresentationMode", label: "velm.menu.presentation", icon: Monitor },
  { id: "KeyboardShortcuts", label: "velm.menu.shortcuts", icon: Keyboard },
  { id: "Documentation", label: "velm.menu.documentation", icon: BookOpen },
  { id: "About", label: "velm.menu.about", icon: Info },
] as const satisfies readonly { id: VelmHostCommand; label: AppTextKey; icon: typeof Command }[];

const FAILURE_TEXT = {
  unauthorized: "velm.failed.unauthorized",
  "api-unreachable": "velm.failed.apiUnreachable",
  "init-timeout": "velm.failed.initTimeout",
  internal: "velm.failed.internal",
} as const satisfies Record<VelmFailure, AppTextKey>;

function VelmNotice(props: {
  icon: typeof CircleAlert;
  tone?: "danger" | undefined;
  title: string;
  description: string;
  detail?: string | null | undefined;
  children?: JSX.Element;
}): JSX.Element {
  const Icon = props.icon;
  return (
    <div class="velm-notice" role="alert">
      <span class="velm-notice-mark" data-tone={props.tone} aria-hidden="true">
        <Icon class="velm-notice-icon" />
      </span>
      <p class="velm-notice-title">{props.title}</p>
      <p class="velm-notice-description">{props.description}</p>
      <Show when={props.detail}>{(detail) => <p class="velm-notice-detail">{detail()}</p>}</Show>
      <Show when={props.children}>
        <div class="velm-notice-actions">{props.children}</div>
      </Show>
    </div>
  );
}

function VelmCoverView(props: {
  cover: VelmCover;
  overFrame: boolean;
  retrying: boolean;
  reloading: boolean;
  onRetry: () => void;
  onReload: () => void;
}): JSX.Element {
  const { t, sourceText } = useText();
  const detail = (cover: VelmCover) =>
    (cover.kind === "down" || cover.kind === "failed") && cover.detail ? sourceText(cover.detail) : null;
  const reloadButton = () => (
    <Button size="sm" variant="secondary" loading={props.reloading} onClick={() => props.onReload()}>
      <RefreshCw aria-hidden="true" />
      {t("velm.reload")}
    </Button>
  );
  return (
    <div class="velm-cover" data-over-frame={props.overFrame ? "" : undefined}>
      <Switch>
        <Match when={props.cover.kind === "starting"}>
          <div class="velm-starting" role="status">
            <Spinner size="lg" />
            <p class="velm-starting-text">{t("velm.starting")}</p>
          </div>
        </Match>
        <Match when={props.cover.kind === "unavailable"}>
          <VelmNotice
            icon={CircleAlert}
            title={t("velm.unavailable.title")}
            description={t("velm.unavailable.description")}
          />
        </Match>
        <Match when={props.cover.kind === "no-webgpu"}>
          <VelmNotice icon={Cpu} title={t("velm.noWebGpu.title")} description={t("velm.noWebGpu.description")}>
            <Button size="sm" variant="secondary" onClick={() => props.onRetry()}>
              {t("common.tryAgain")}
            </Button>
          </VelmNotice>
        </Match>
        <Match when={props.cover.kind === "down"}>
          <VelmNotice
            icon={Power}
            title={t("velm.down.title")}
            description={t("velm.down.description")}
            detail={detail(props.cover)}
          >
            <Button size="sm" variant="secondary" loading={props.retrying} onClick={() => props.onRetry()}>
              {t("common.tryAgain")}
            </Button>
          </VelmNotice>
        </Match>
        <Match when={props.cover.kind === "silent"}>
          <VelmNotice icon={Hourglass} title={t("velm.noAnswer.title")} description={t("velm.noAnswer.description")}>
            {reloadButton()}
          </VelmNotice>
        </Match>
        <Match when={props.cover.kind === "failed" ? props.cover : null}>
          {(failed) => (
            <VelmNotice
              icon={TriangleAlert}
              tone="danger"
              title={t("velm.failed.title")}
              description={t(FAILURE_TEXT[failed().failure])}
              detail={detail(failed())}
            >
              {reloadButton()}
            </VelmNotice>
          )}
        </Match>
      </Switch>
    </div>
  );
}

function fillWindow(surface: HTMLElement): boolean {
  if (typeof surface.showPopover !== "function") return false;
  surface.setAttribute("popover", "manual");
  try {
    surface.showPopover();
    return true;
  } catch {
    surface.removeAttribute("popover");
    return false;
  }
}

function VelmCommandsMenu(props: {
  onCommand: (id: VelmHostCommand) => void;
  onOpenSettings?: ((source: HTMLElement | null) => void) | undefined;
}): JSX.Element {
  const { t } = useText();
  let trigger: HTMLButtonElement | undefined;
  return (
    <DropdownMenu.Root placement="bottom-end" gutter={4} modal={false}>
      <DropdownMenu.Trigger
        ref={(element: HTMLButtonElement) => {
          trigger = element;
        }}
        class={`${buttonVariants({ variant: "ghost", size: "icon-sm" })} ui-icon-button`}
        aria-label={t("velm.menu.label")}
      >
        <Ellipsis aria-hidden="true" />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content class="velm-commands-menu">
          <For each={COMMAND_ITEMS}>
            {(item) => {
              const Icon = item.icon;
              return (
                <DropdownMenu.Item onSelectAfterClose={() => props.onCommand(item.id)}>
                  <Icon aria-hidden="true" />
                  {t(item.label)}
                </DropdownMenu.Item>
              );
            }}
          </For>
          <Show when={props.onOpenSettings}>
            {(open) => (
              <DropdownMenu.Item onSelectAfterClose={() => open()(trigger ?? null)}>
                <Settings aria-hidden="true" />
                {t("velm.menu.settings")}
              </DropdownMenu.Item>
            )}
          </Show>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

export function VelmPageView(props: VelmPageViewProps): JSX.Element {
  const { t } = useText();
  const covered = () => !props.view.live || props.view.cover !== null;
  let surface: HTMLDivElement | undefined;
  let frameElement: HTMLIFrameElement | undefined;
  let mode: "full-screen" | "fill" | null = null;

  const focusBoard = () => {
    if (frameElement && document.activeElement !== frameElement) frameElement.focus({ preventScroll: true });
  };
  const presenting = () => untrack(() => props.view.presenting);

  const begin = (element: HTMLElement) => {
    if (document.fullscreenEnabled && typeof element.requestFullscreen === "function") {
      mode = "full-screen";
      element.requestFullscreen({ navigationUI: "hide" }).then(
        () => {
          if (presenting() && mode === "full-screen") focusBoard();
          else if (document.fullscreenElement === element) void document.exitFullscreen().catch(() => undefined);
        },
        () => {
          if (!presenting() || mode !== "full-screen") return;
          mode = fillWindow(element) ? "fill" : null;
          focusBoard();
        },
      );
      return;
    }
    mode = fillWindow(element) ? "fill" : null;
    focusBoard();
  };

  const finish = (element: HTMLElement) => {
    mode = null;
    if (document.fullscreenElement === element) void document.exitFullscreen().catch(() => undefined);
    element.removeAttribute("popover");
  };

  createEffect(
    () => props.view.presenting,
    (next, previous) => {
      if (!surface) return;
      if (next) begin(surface);
      else if (previous === true) finish(surface);
    },
  );

  onSettled(() => {
    const left = () => {
      if (mode !== "full-screen" || !surface || document.fullscreenElement === surface) return;
      mode = null;
      if (presenting()) props.onEndPresentation?.();
    };
    document.addEventListener("fullscreenchange", left);
    return () => {
      document.removeEventListener("fullscreenchange", left);
      if (surface) finish(surface);
    };
  });

  const runCommand = (id: VelmHostCommand) => {
    focusBoard();
    props.onCommand?.(id);
  };

  return (
    <section class="velm-page" aria-label={t("velm.title")} data-presenting={props.view.presenting ? "" : undefined}>
      <PageHeader title={t("velm.title")} onBack={props.onBack} frame={props.frame} headingRef={props.onHeading}>
        <div class="velm-tools">
          <Show when={props.view.reconnecting}>
            <span class="velm-status" role="status">
              <Spinner size="sm" />
              {t("velm.reconnecting")}
            </span>
          </Show>
          <Show when={props.onCommand && props.view.live && props.view.cover === null}>
            <VelmCommandsMenu onCommand={runCommand} onOpenSettings={props.onOpenSettings} />
          </Show>
          <Show when={props.view.frame !== null && props.view.cover === null}>
            <IconButton
              variant="ghost"
              label={t("velm.reload")}
              loading={props.view.reloading}
              onClick={() => props.onReload()}
            >
              <RefreshCw aria-hidden="true" />
            </IconButton>
          </Show>
        </div>
      </PageHeader>
      <div
        ref={(element) => {
          surface = element;
        }}
        class="velm-surface"
      >
        <Show when={props.view.frame} keyed>
          {(frame) => (
            <iframe
              class="velm-frame"
              src={frame.url}
              title={t("velm.frameTitle")}
              data-shown={props.view.live ? "" : undefined}
              data-covered={props.view.cover ? "" : undefined}
              inert={covered()}
              aria-hidden={covered() ? "true" : undefined}
              ref={(element) => {
                frameElement = element;
                props.onFrame(element);
              }}
              onLoad={() => props.onFrameLoad()}
            />
          )}
        </Show>
        <Show when={props.view.cover}>
          {(cover) => (
            <VelmCoverView
              cover={cover()}
              overFrame={props.view.live}
              retrying={props.view.retrying}
              reloading={props.view.reloading}
              onRetry={props.onRetry}
              onReload={props.onReload}
            />
          )}
        </Show>
      </div>
    </section>
  );
}
