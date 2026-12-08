import { render } from "@solidjs/web";
import { I18nProvider } from "../../i18n-context";
import { syncLogoColor } from "../../logo-color";
import { DynamicIslandSurface } from "./DynamicIslandSurface";
import "./dynamic-island-window.css";

export function mountHelperSurface(root: HTMLElement): void {
  syncLogoColor();
  render(
    () => (
      <I18nProvider waitForLanguage>
        <DynamicIslandSurface />
      </I18nProvider>
    ),
    root,
  );
}
