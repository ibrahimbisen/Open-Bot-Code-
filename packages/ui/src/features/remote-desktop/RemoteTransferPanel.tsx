import { Button, X } from "@codebot/ui";
import { useText } from "@codebot/ui/text";
import { For, Show } from "solid-js";
import type { RemoteTransferError, RemoteTransferJob } from "./remote-file-transfer-client";

function errorKey(error: RemoteTransferError | undefined) {
  switch (error) {
    case "disabled":
      return "remoteDesktop.transfers.error.disabled";
    case "too_large":
      return "remoteDesktop.transfers.error.too_large";
    case "disk_full":
      return "remoteDesktop.transfers.error.disk_full";
    case "bad_name":
      return "remoteDesktop.transfers.error.bad_name";
    case "network":
      return "remoteDesktop.transfers.error.network";
    default:
      return "remoteDesktop.transfers.error.failed";
  }
}

export function RemoteTransferPanel(props: {
  jobs: readonly RemoteTransferJob[];
  onCancel: (id: string) => void;
  onClear: () => void;
}) {
  const { t } = useText();
  const percent = (job: RemoteTransferJob) => (job.size === 0 ? 100 : Math.floor((job.sent / job.size) * 100));
  const status = (job: RemoteTransferJob) => {
    if (job.state === "done") return t("remoteDesktop.transfers.done", { name: job.finalName ?? job.name });
    if (job.state === "cancelled") return t("remoteDesktop.transfers.cancelled");
    if (job.state === "failed") {
      return t(errorKey(job.error));
    }
    return t("remoteDesktop.transfers.sending");
  };
  const finished = () => props.jobs.some((job) => job.state !== "queued" && job.state !== "sending");
  return (
    <Show when={props.jobs.length > 0}>
      <section class="no-drag remote-transfer-panel" aria-label={t("remoteDesktop.transfers.label")}>
        <For each={props.jobs}>
          {(job) => (
            <div class={["remote-transfer-row", { "remote-transfer-failed": job.state === "failed" }]}>
              <span class="remote-transfer-name" title={job.name}>
                {job.name}
              </span>
              <Show when={job.state === "queued" || job.state === "sending"}>
                <Button
                  type="button"
                  size="icon-sm"
                  variant="ghost"
                  aria-label={t("remoteDesktop.transfers.cancel", { name: job.name })}
                  onClick={() => props.onCancel(job.id)}
                >
                  <X size={14} aria-hidden="true" />
                </Button>
              </Show>
              <Show when={job.state === "queued" || job.state === "sending"}>
                <div
                  class="remote-transfer-bar"
                  role="progressbar"
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-valuenow={percent(job)}
                  aria-label={t("remoteDesktop.transfers.progress", { name: job.name, percent: percent(job) })}
                >
                  <span style={{ width: `${percent(job)}%` }} />
                </div>
              </Show>
              <span class="remote-transfer-status" role={job.state === "failed" ? "alert" : undefined}>
                {status(job)}
              </span>
            </div>
          )}
        </For>
        <Show when={finished()}>
          <Button type="button" size="sm" variant="ghost" onClick={props.onClear}>
            {t("remoteDesktop.transfers.clear")}
          </Button>
        </Show>
      </section>
    </Show>
  );
}
