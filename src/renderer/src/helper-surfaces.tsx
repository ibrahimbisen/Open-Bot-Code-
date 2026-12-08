import { render } from "@solidjs/web";
import { syncAppearance } from "./appearance-choice";
import { BrowserDockSurface } from "./features/browser/BrowserDockSurface";
import { ComputerUseHighlightSurface } from "./features/computer-use/ComputerUseHighlightSurface";
import { ComputerUsePermissionHelp, permissionFromQuery } from "./features/computer-use/ComputerUsePermissionHelp";
import { I18nProvider } from "./i18n-context";
import { syncLogoColor } from "./logo-color";
import "./styles.css";

export function mountHelperSurface(root: HTMLElement, query: URLSearchParams): void {
  const surface = query.get("surface");
  syncAppearance({ sweep: false });
  syncLogoColor();
  render(() => {
    if (surface === "browser-dock")
      return (
        <I18nProvider waitForLanguage>
          <BrowserDockSurface />
        </I18nProvider>
      );
    if (surface === "computer-use-highlight")
      return (
        <I18nProvider waitForLanguage>
          <ComputerUseHighlightSurface />
        </I18nProvider>
      );
    if (surface === "computer-use-permission-help")
      return (
        <I18nProvider waitForLanguage>
          <ComputerUsePermissionHelp
            permission={permissionFromQuery(window.location.search)}
            sunshine={query.get("application") === "sunshine"}
          />
        </I18nProvider>
      );
    throw new Error(`Unknown helper surface: ${String(surface)}.`);
  }, root);
}
