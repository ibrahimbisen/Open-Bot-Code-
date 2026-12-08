import { createLazyFileRoute } from "@tanstack/solid-router";
import { createSignal, lazy, onSettled, Show } from "solid-js";

const CodeBotPlayground = lazy(() =>
  import("@codebot/renderer-preview").then((module) => ({ default: module.CodeBotPlayground })),
);

export const Route = createLazyFileRoute("/app-preview")({ component: AppPreviewPage });

export function AppPreviewPage() {
  const [mounted, setMounted] = createSignal(false);
  onSettled(() => {
    setMounted(true);
  });

  return (
    <div id="root" class="codebot-playground-root" data-preview-variant="landing">
      <Show
        when={mounted()}
        fallback={<div class="codebot-playground-loading" role="status" aria-label="Loading CodeBot preview" />}
      >
        <CodeBotPlayground variant="landing" />
      </Show>
    </div>
  );
}
