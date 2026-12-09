import type { RemoteDesktopSession } from "@codebot/contracts/ipc";
import type { AppTextKey } from "@codebot/i18n";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@codebot/ui";
import { useText } from "@codebot/ui/text";
import { createMemo, Show } from "solid-js";
import { z } from "zod";

export const REMOTE_DESKTOP_STREAM_QUALITIES = ["auto", "high", "balanced", "low"] as const;
export type RemoteDesktopStreamQuality = (typeof REMOTE_DESKTOP_STREAM_QUALITIES)[number];
export type StreamQualityChange = "lower" | "raise" | "mode";

export interface StreamQualityInfo {
  mode: RemoteDesktopStreamQuality;
  width: number;
  height: number;
  fps: number;
}

const QUALITY_PARAM = "codebotQuality";

const QUALITY_LABEL = {
  auto: "remoteDesktop.quality.auto",
  high: "remoteDesktop.quality.high",
  balanced: "remoteDesktop.quality.balanced",
  low: "remoteDesktop.quality.low",
} as const satisfies Record<RemoteDesktopStreamQuality, AppTextKey>;

export const STREAM_QUALITY_CHANGE_LABEL = {
  lower: "remoteDesktop.quality.lowering",
  raise: "remoteDesktop.quality.raising",
  mode: "remoteDesktop.quality.changing",
} as const satisfies Record<StreamQualityChange, AppTextKey>;

export const streamQualityMessageSchema = z.object({
  source: z.literal("codebot-moonlight"),
  type: z.literal("stream-quality"),
  sessionId: z.string().min(1),
  mode: z.enum(REMOTE_DESKTOP_STREAM_QUALITIES),
  width: z.number().int().positive(),
  height: z.number().int().positive(),
  fps: z.number().int().positive(),
  change: z.enum(["lower", "raise", "mode"]).optional(),
});

export function viewerSourceWithQuality(session: RemoteDesktopSession, quality: RemoteDesktopStreamQuality): string {
  const url = new URL(session.viewerUrl);
  if (url.protocol === "http:" || url.protocol === "https:") url.searchParams.set(QUALITY_PARAM, quality);
  return `${url.href}#${session.viewerGrant}`;
}

export function postStreamQuality(
  frame: HTMLIFrameElement | undefined,
  session: RemoteDesktopSession | undefined,
  quality: RemoteDesktopStreamQuality,
): void {
  if (!session) return;
  const origin = new URL(session.viewerUrl).origin;
  if (origin === "null") return;
  frame?.contentWindow?.postMessage({ source: "codebot", type: "stream-quality", mode: quality }, origin);
}

interface QualityOption {
  value: RemoteDesktopStreamQuality;
  label: string;
}

export function RemoteDesktopQualityControl(props: {
  quality: RemoteDesktopStreamQuality;
  info: StreamQualityInfo;
  disabled: boolean;
  onChange: (quality: RemoteDesktopStreamQuality) => void;
}) {
  const { t } = useText();
  const options = createMemo<QualityOption[]>(() =>
    REMOTE_DESKTOP_STREAM_QUALITIES.map((value) => ({ value, label: t(QUALITY_LABEL[value]) })),
  );
  const selected = createMemo(() => options().find((option) => option.value === props.quality));
  return (
    <div class="no-drag remote-desktop-quality-controls">
      <Select<QualityOption>
        class="remote-desktop-quality-select"
        options={options()}
        optionValue="value"
        optionTextValue="label"
        value={selected()}
        disabled={props.disabled}
        onChange={(option) => option && props.onChange(option.value)}
        itemComponent={(item) => <SelectItem item={item.item}>{item.item.rawValue.label}</SelectItem>}
      >
        <SelectTrigger size="sm" aria-label={t("remoteDesktop.quality.label")}>
          <SelectValue<QualityOption>>{(state) => state.selectedOption()?.label}</SelectValue>
        </SelectTrigger>
        <SelectContent class="remote-desktop-display-select-content" />
      </Select>
      <Show when={props.info.mode === props.quality}>
        <span class="remote-desktop-quality-detail">
          {t("remoteDesktop.quality.detail", {
            width: props.info.width,
            height: props.info.height,
            fps: props.info.fps,
          })}
        </span>
      </Show>
    </div>
  );
}
