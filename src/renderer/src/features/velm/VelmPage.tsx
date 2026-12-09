import { useText } from "@codebot/ui/text";
import type { JSX } from "@solidjs/web";
import { createEffect } from "solid-js";
import { createPageHeaderFrame } from "../window/page-header-frame";
import { useWindowPage } from "../window/window-page-context";
import { VelmPageView } from "./VelmPageView";
import { velmPort } from "./velm-port";
import { createVelmSession } from "./velm-session";

export function VelmPage(props: { shown: boolean }): JSX.Element {
  const windowPage = useWindowPage();
  const headerFrame = createPageHeaderFrame();
  const { format } = useText();
  // The app's own clock (the system's 12/24-hour setting, else its language's), so Velm's times read like the app's.
  const session = createVelmSession(
    velmPort(),
    () => props.shown,
    () => (format.hour12 ? "12" : "24"),
  );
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
      onHeading={(element) => {
        heading = element;
      }}
    />
  );
}
