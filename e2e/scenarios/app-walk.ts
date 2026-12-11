// APP-QA scenario: walks the real app page (mode `app`) by clicking: the first-run screen and "Use free models" (offline,
// so its download failure shows), then Settings and Velm buttons when the main view is there, and records the page's text, renderer errors and console errors at each
// stop. Only with CODEBOT_E2E_APPWALK=1: `CODEBOT_E2E_APPWALK=1 e2e/run.sh --tauri-only --tauri-mode app
//  --run-id awN --tauri-scenarios app-walk`.
import type { Scenario, ScenarioReturn } from "../harness/scenario";

declare global {
  interface Window {
    __walkErrors?: string[];
  }
}

interface Stop {
  [key: string]: string | number | boolean | null | string[];
  after: string;
  clicked: boolean;
  text: string;
  errors: string[];
}

const STOPS: { label: string; match: string }[] = [
  { label: "free-models", match: "Use free models" },
  { label: "settings", match: "Settings" },
  { label: "velm", match: "Velm" },
];

async function click(page: Parameters<Scenario["run"]>[0]["page"], match: string): Promise<boolean> {
  return page.evaluate((needle) => {
    if (!window.__walkErrors) {
      const log: string[] = [];
      window.__walkErrors = log;
      window.addEventListener("error", (event) => log.push(`error: ${event.message}`));
      window.addEventListener("unhandledrejection", (event) => log.push(`rejection: ${String(event.reason)}`));
      const original = console.error.bind(console);
      console.error = (...args: unknown[]) => {
        log.push(`console.error: ${args.map(String).join(" ").slice(0, 300)}`);
        original(...args);
      };
    }
    const wanted = needle.toLowerCase();
    const buttons = Array.from(document.querySelectorAll<HTMLElement>("button, [role=button], a, [role=tab]"));
    const hit = buttons.find((element) => {
      const label = (element.getAttribute("aria-label") ?? element.textContent ?? "").replace(/\s+/gu, " ").trim();
      return label.toLowerCase().includes(wanted);
    });
    hit?.click();
    return hit !== undefined;
  }, match);
}

async function snapshot(page: Parameters<Scenario["run"]>[0]["page"]): Promise<{ text: string; errors: string[] }> {
  return page.evaluate(
    () => ({
      text: (document.body?.innerText ?? "").replace(/\s+/gu, " ").trim().slice(0, 400),
      errors: (window.__walkErrors ?? []).slice(0, 20),
    }),
    null,
  );
}

export const appWalk: Scenario = {
  id: "app-walk",
  phase: "first",
  title: "Walk the real app page by clicking: first run, free models, settings, Velm",
  async run(context): Promise<ScenarioReturn> {
    const stops: Stop[] = [];
    await click(context.page, "no-such-button");
    for (const stop of STOPS) {
      const clicked = await click(context.page, stop.match);
      await new Promise((done) => setTimeout(done, 2_500));
      const state = await snapshot(context.page);
      stops.push({ after: stop.label, clicked, ...state });
    }
    return {
      outcome: { rendererErrors: stops.flatMap((stop) => stop.errors).length },
      evidence: { stops, pageErrors: context.app.pageErrors.slice(0, 10) },
    };
  },
};

export const APP_WALK_SCENARIOS: Scenario[] = [appWalk];
