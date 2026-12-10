import { useText } from "@codebot/ui/text";
import type { JSX } from "@solidjs/web";
import { createEffect } from "solid-js";
import { useI18n } from "../../i18n-context";
import { useSettings } from "../settings/settings-context";
import { createPageHeaderFrame } from "../window/page-header-frame";
import { useWindowPage } from "../window/window-page-context";
import { VelmPageView } from "./VelmPageView";
import { velmLocale } from "./velm-embed-protocol";
import { velmPort } from "./velm-port";
import { createVelmSession } from "./velm-session";

export function VelmPage(props: { shown: boolean }): JSX.Element {
  const windowPage = useWindowPage();
  const headerFrame = createPageHeaderFrame();
  const { format } = useText();
  const i18n = useI18n();
  const settings = useSettings();
  const openSettings = (source: HTMLElement | null) => settings.openAppSettings(source, "velm");
  const session = createVelmSession(velmPort(), () => props.shown, {
    clock: () => (format.hour12 ? "12" : "24"),
    locale: () => velmLocale(i18n.language(), navigator.language),
    openSettings: () => openSettings(null),
  });
  let heading: HTMLHeadingElement | undefined;

  createEffect(
    () => props.shown,
    (shown, previous) => {
      if (!shown || previous !== false) return;
      queueMicrotask(() => heading?.focus({ preventScroll: true }));
    },
  );

  return (
    <VelmPageView
      view={session.view()}
      frame={headerFrame()}
      onBack={windowPage.closeVelm}
      onRetry={session.retry}
      onReload={session.reload}
      onFrame={session.attachFrame}
      onFrameLoad={session.frameLoaded}
      onCommand={session.runCommand}
      onOpenSettings={openSettings}
      onEndPresentation={session.endPresentation}
      onHeading={(element) => {
        heading = element;
      }}
    />
  );
}
