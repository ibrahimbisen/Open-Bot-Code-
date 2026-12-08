import { render } from "@solidjs/web";
import { syncAppearance } from "../../appearance-choice";
import { I18nProvider } from "../../i18n-context";
import { syncLogoColor } from "../../logo-color";
import { AgentDockSurface } from "./AgentDockSurface";
import "./agent-dock-window.css";

export function mountHelperSurface(root: HTMLElement): void {
  syncAppearance({ sweep: false });
  syncLogoColor();
  render(
    () => (
      <I18nProvider waitForLanguage>
        <AgentDockSurface />
      </I18nProvider>
    ),
    root,
  );
}
