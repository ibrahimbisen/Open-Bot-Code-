import type { AppTextKey } from "@codebot/i18n";
import { Button, CircleAlert, Cpu, Hourglass, IconButton, Power, RefreshCw, Spinner, TriangleAlert } from "@codebot/ui";
import { PageHeader, type PageHeaderFrame } from "@codebot/ui/features/window/PageHeader";
import { useText } from "@codebot/ui/text";
import type { JSX } from "@solidjs/web";
import { Match, Show, Switch } from "solid-js";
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
}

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

export function VelmPageView(props: VelmPageViewProps): JSX.Element {
  const { t } = useText();
  const covered = () => !props.view.live || props.view.cover !== null;
  return (
    <section class="velm-page" aria-label={t("velm.title")}>
      <PageHeader title={t("velm.title")} onBack={props.onBack} frame={props.frame} headingRef={props.onHeading}>
        <div class="velm-tools">
          <Show when={props.view.reconnecting}>
            <span class="velm-status" role="status">
              <Spinner size="sm" />
              {t("velm.reconnecting")}
            </span>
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
      <div class="velm-surface">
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
              ref={(element) => props.onFrame(element)}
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
