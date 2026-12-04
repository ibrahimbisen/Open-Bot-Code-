import type { DynamicIslandViewState } from "@codebot/ui";
import type { JSX } from "@solidjs/web";
import { For } from "solid-js";
import { fn } from "storybook/test";
import type { Meta, StoryObj } from "storybook-solidjs-vite";
import { StoryMenuBar } from "./DynamicIslandDisplayComparison";
import { type IslandFocus, type IslandVariant, PrototypeIsland } from "./island-dashboard-prototype";
import { ISLAND_SCENARIOS, type IslandScenario, islandDashboard } from "./island-dashboard-prototype-fixtures";
import "./DynamicIslandDashboardPrototype.css";

const onOpen = fn().mockName("open-agent-chat");
const onAction = fn().mockName("island-action");

interface Screen {
  title: string;
  detail: string;
  state: DynamicIslandViewState;
  focus: IslandFocus;
}

function screensFor(scenario: IslandScenario): Screen[] {
  const screens: Screen[] = [
    { title: "At a glance", detail: "Not hovered. Hover it to open.", state: "compact", focus: "overview" },
    { title: "On hover", detail: "Every agent at once", state: "expanded", focus: "overview" },
  ];
  if (islandDashboard(scenario).needsYou.length > 0) {
    screens.push({
      title: "Pops open by itself",
      detail: "A new request arrives",
      state: "expanded",
      focus: "urgent",
    });
  }
  return screens;
}

function IslandPrototypeStage(props: { variant: IslandVariant; scenario: IslandScenario }): JSX.Element {
  return (
    <main class="dynamic-island-story-stage island-proto-stage">
      <h2 class="island-proto-stage-title">{ISLAND_SCENARIOS[props.scenario]}</h2>
      <div class="island-proto-stage-grid">
        <For each={screensFor(props.scenario)}>
          {(screen) => (
            <section class="dynamic-island-story-screen island-proto-screen" aria-label={`${screen.title} preview`}>
              <StoryMenuBar />
              <div class="dynamic-island-story-anchor">
                <PrototypeIsland
                  variant={props.variant}
                  board={islandDashboard(props.scenario)}
                  defaultState={screen.state}
                  focus={screen.focus}
                  onOpen={onOpen}
                  onAction={onAction}
                />
              </div>
              <div class="dynamic-island-story-display-label">
                <strong>{screen.title}</strong>
                <span>{screen.detail}</span>
              </div>
            </section>
          )}
        </For>
      </div>
    </main>
  );
}

const meta = {
  title: "Prototypes/Dynamic Island status",
  parameters: { layout: "fullscreen", a11y: { test: "error" } },
} satisfies Meta;

export default meta;
type Story = StoryObj<typeof meta>;

function story(variant: IslandVariant, scenario: IslandScenario, name: string): Story {
  return { name, render: () => <IslandPrototypeStage variant={variant} scenario={scenario} /> };
}

/** A. One grouped list: Needs you, Working, New replies, Finished. */
export const ListMixed: Story = story("a", "mixed", "A. Grouped list");
export const ListIdle: Story = story("a", "idle", "A1. Grouped list, idle");
export const ListOne: Story = story("a", "one", "A2. Grouped list, 1 working");
export const ListSix: Story = story("a", "six", "A3. Grouped list, 6 working");
export const ListMany: Story = story("a", "many", "A4. Grouped list, many agents");

/** B. A grid of agent tiles with a detail area for the tile under the pointer. */
export const GridMixed: Story = story("b", "mixed", "B. Agent grid and detail");
export const GridIdle: Story = story("b", "idle", "B1. Agent grid, idle");
export const GridOne: Story = story("b", "one", "B2. Agent grid, 1 working");
export const GridSix: Story = story("b", "six", "B3. Agent grid, 6 working");
export const GridMany: Story = story("b", "many", "B4. Agent grid, many agents");

/** C. Notification cards: each request is its own card; working and replies are folded stacks. */
export const CardsMixed: Story = story("c", "mixed", "C. Card stacks");
export const CardsIdle: Story = story("c", "idle", "C1. Card stacks, idle");
export const CardsOne: Story = story("c", "one", "C2. Card stacks, 1 working");
export const CardsSix: Story = story("c", "six", "C3. Card stacks, 6 working");
export const CardsMany: Story = story("c", "many", "C4. Card stacks, many agents");
