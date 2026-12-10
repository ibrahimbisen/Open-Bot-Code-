import type { JSX } from "@solidjs/web";
import { createEffect, createSignal, Loading, Show } from "solid-js";
import { VelmPage } from "../../lazy-views";
import { usePlatform } from "../../platform";
import { useWindowPage } from "../window/window-page-context";
import { useVelmHostEvents, velmAvailableOn } from "./velm-actions";
import { velmStartRequested } from "./velm-settings";
import "./velm.css";

export function VelmStage(): JSX.Element {
  const platform = usePlatform();
  const windowPage = useWindowPage();
  const shown = () => windowPage.page() === "velm";
  const [opened, setOpened] = createSignal(false);
  useVelmHostEvents();

  createEffect(
    () => shown() || (velmStartRequested() && velmAvailableOn(platform)),
    (value) => {
      if (value) setOpened(true);
    },
  );

  return (
    <Show when={platform.chatWindow === null && !platform.landingPreview && opened()}>
      <div
        class={shown() ? "conversation-panel window-page velm-stage" : "velm-stage"}
        data-hidden={shown() ? undefined : ""}
        inert={!shown()}
        aria-hidden={shown() ? undefined : "true"}
      >
        <Loading>
          <VelmPage shown={shown()} />
        </Loading>
      </div>
    </Show>
  );
}
