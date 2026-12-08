import type { DynamicIslandAction } from "@codebot/contracts/ipc";
import type { DynamicIslandViewState } from "@codebot/ui";
import { CodeBotDynamicIsland } from "@codebot/ui/features/dynamic-island/CodeBotDynamicIsland";
import type { IslandBoardFocus } from "@codebot/ui/features/dynamic-island/IslandBoard";
import type { JSX } from "@solidjs/web";
import { createSignal, untrack } from "solid-js";
import { fn } from "storybook/test";
import type { Meta, StoryObj } from "storybook-solidjs-vite";
import { DynamicIslandDisplayComparison } from "./DynamicIslandDisplayComparison";
import {
  type IslandBoardScenario,
  islandBoard,
  islandBoardPresentation,
  resolveIslandBoardAction,
} from "./dynamic-island-board-fixtures";

interface AgentListDemoProps {
  scenario: IslandBoardScenario;
  defaultState?: DynamicIslandViewState;
  focus?: IslandBoardFocus;
  onAction: (action: DynamicIslandAction) => Promise<boolean> | undefined;
}

function AgentListDemo(props: AgentListDemoProps): JSX.Element {
  const [board, setBoard] = createSignal(untrack(() => islandBoard(props.scenario)));
  return (
    <DynamicIslandDisplayComparison
      tall
      defaultState={props.defaultState}
      renderIsland={(preview) => (
        <CodeBotDynamicIsland
          presentation={islandBoardPresentation(board())}
          state={preview.state()}
          displayMode={preview.displayMode}
          focus={props.focus}
          suppressInitialHover
          inlineReply
          onStateChange={preview.onStateChange}
          onAction={(action) => {
            setBoard((current) => resolveIslandBoardAction(current, action));
            return props.onAction(action);
          }}
        />
      )}
    />
  );
}

const meta = {
  title: "Window/Dynamic Island/Agent list",
  component: AgentListDemo,
  args: { scenario: "mixed", defaultState: "compact", onAction: fn() },
  argTypes: {
    scenario: { control: "select", options: ["idle", "one", "six", "mixed", "many"] },
    defaultState: { control: "select", options: ["compact", "expanded"] },
    focus: { control: "select", options: ["overview", "urgent"] },
  },
  parameters: { layout: "fullscreen", a11y: { test: "error" } },
} satisfies Meta<typeof AgentListDemo>;

export default meta;
type Story = StoryObj<typeof meta>;

export const Idle: Story = { args: { scenario: "idle" } };

export const OneWorking: Story = { args: { scenario: "one" } };

export const OneWorkingOpen: Story = { args: { scenario: "one", defaultState: "expanded" } };

export const SixWorking: Story = { args: { scenario: "six" } };

export const SixWorkingOpen: Story = { args: { scenario: "six", defaultState: "expanded" } };

export const NeedsYouMixed: Story = { args: { scenario: "mixed" } };

export const NeedsYouMixedOpen: Story = { args: { scenario: "mixed", defaultState: "expanded" } };

export const NeedsYouPopsOpen: Story = { args: { scenario: "mixed", defaultState: "expanded", focus: "urgent" } };

export const ManyAgents: Story = { args: { scenario: "many" } };

export const ManyAgentsOpen: Story = { args: { scenario: "many", defaultState: "expanded" } };

export const ManyAgentsPopsOpen: Story = { args: { scenario: "many", defaultState: "expanded", focus: "urgent" } };
