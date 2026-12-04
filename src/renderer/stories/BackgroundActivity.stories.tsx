import type { AgentBackgroundProcess, BackgroundProcess, ConversationSubagent } from "@codebot/contracts/ipc";
import { BackgroundActivityPanel } from "@codebot/ui/features/agents/BackgroundActivity";
import { useText } from "@codebot/ui/text";
import type { JSX } from "@solidjs/web";
import type { Meta, StoryObj } from "storybook-solidjs-vite";

const STARTED = Date.now();
const AGENT_ID = "chief";

function at(secondsAgo: number): string {
  return new Date(STARTED - secondsAgo * 1_000).toISOString();
}

const RUNNING_SUBAGENTS: ConversationSubagent[] = [
  {
    id: "pricing",
    title: "Check the pricing page against the plan limits",
    agentType: "Explore",
    prompt:
      "Check the pricing page against the plan limits. Give the file and line of each finding. Do not change files.",
    status: "running",
    startedAt: at(48),
    endedAt: null,
    steps: [
      {
        id: "pricing:0",
        kind: "thinking",
        text: "The pricing page probably reads its limits from a shared plan table.",
      },
      { id: "pricing:1", kind: "search", text: "agentLimit" },
      { id: "pricing:2", kind: "read", text: "apps/auth-api/src/components/pricing/PricingPage.tsx" },
    ],
    error: null,
    background: true,
  },
];

const FINISHED_SUBAGENTS: ConversationSubagent[] = [
  {
    id: "notes",
    title: "Write the release notes for 0.42",
    agentType: "general-purpose",
    prompt: "Write the release notes for 0.42 from changelog.d. Group them into New, Better and Fixed.",
    status: "completed",
    startedAt: at(900),
    endedAt: at(780),
    steps: [
      { id: "notes:0", kind: "command", text: "git log v0.41.0..HEAD --oneline" },
      { id: "notes:1", kind: "edit", text: "release-notes-0.42.md" },
      { id: "notes:2", kind: "text", text: "The draft has 12 entries in 3 groups: New, Better and Fixed." },
    ],
    error: null,
  },
  {
    id: "staging",
    title: "Read the staging logs",
    agentType: "general-purpose",
    prompt: "Read the staging logs of the last hour and list each error.",
    status: "failed",
    startedAt: at(1_500),
    endedAt: at(1_440),
    steps: [{ id: "staging:0", kind: "command", text: "wrangler tail codebot-staging --format=json" }],
    error: "Wrangler is not signed in.",
  },
];

const RUNNING_PROCESSES: AgentBackgroundProcess[] = [
  {
    agentId: AGENT_ID,
    id: "b7k2p9",
    kind: "local_bash",
    title: "Run the end-to-end tests",
    command: "bun run test:e2e -- --grep checkout",
    status: "running",
    startedAt: at(95),
    endedAt: null,
    exitCode: null,
    summary: null,
    output: null,
  },
  {
    agentId: AGENT_ID,
    id: "m3x8q1",
    kind: "monitor",
    title: "Watch the deploy log for errors",
    command: "tail -f deploy.log | grep --line-buffered ERROR",
    status: "running",
    startedAt: at(310),
    endedAt: null,
    exitCode: null,
    summary: null,
    output: null,
  },
];

const FINISHED_PROCESSES: AgentBackgroundProcess[] = [
  {
    agentId: AGENT_ID,
    id: "b1c4d7",
    kind: "local_bash",
    title: "Build the web client",
    command: "bun run build:web",
    status: "completed",
    startedAt: at(1_200),
    endedAt: at(1_130),
    exitCode: 0,
    summary: 'Background command "Build the web client" completed (exit code 0)',
    output:
      "vite v7.1.4 building for production...\n✓ 1843 modules transformed.\ndist/index.html  1.21 kB\ndist/assets/index.js  812.40 kB\n✓ built in 41.20s",
  },
  {
    agentId: AGENT_ID,
    id: "b9e2f5",
    kind: "local_bash",
    title: "Run the type check",
    command: "bun run typecheck:renderer",
    status: "failed",
    startedAt: at(2_000),
    endedAt: at(1_960),
    exitCode: 2,
    summary: 'Background command "Run the type check" failed with exit code 2',
    output:
      "src/renderer/src/features/billing/Plans.tsx(42,7): error TS2322: Type 'string' is not assignable to type 'number'.",
  },
  {
    agentId: AGENT_ID,
    id: "b0a3c6",
    kind: "local_bash",
    title: "Start the preview server",
    command: "bun run preview --port 4173",
    status: "stopped",
    startedAt: at(4_000),
    endedAt: at(3_400),
    exitCode: null,
    summary: null,
    output: null,
  },
];

const PROGRAMS: BackgroundProcess[] = [
  {
    id: "41922:1764800000000",
    pid: 41_922,
    command: "node node_modules/.bin/vite --port 5173",
    startedAt: STARTED - 3_600_000,
    ports: [5173],
    agentId: AGENT_ID,
  },
];

function PopoverSurface(props: { children: JSX.Element }) {
  const { t } = useText();
  return (
    <div class="ui-popover-menu-surface background-activity-popover">
      <p class="background-activity-title">{t("agent.background.title")}</p>
      {props.children}
    </div>
  );
}

const meta = {
  title: "Agents/Background activity",
  component: BackgroundActivityPanel,
  args: { subagents: [], processes: [] },
  parameters: { layout: "centered", a11y: { test: "error" } },
  decorators: [(Story) => <PopoverSurface>{Story()}</PopoverSurface>],
} satisfies Meta<typeof BackgroundActivityPanel>;

export default meta;
type Story = StoryObj<typeof meta>;

export const Empty: Story = {};

export const SubagentsOnly: Story = {
  args: { subagents: [...RUNNING_SUBAGENTS, ...FINISHED_SUBAGENTS] },
};

export const ProcessesOnly: Story = {
  args: { processes: RUNNING_PROCESSES },
};

export const SubagentsAndProcesses: Story = {
  args: { subagents: RUNNING_SUBAGENTS, processes: [...RUNNING_PROCESSES, ...FINISHED_PROCESSES] },
};

export const AllFinished: Story = {
  args: { subagents: FINISHED_SUBAGENTS, processes: FINISHED_PROCESSES },
};

export const ProgramsLeftRunning: Story = {
  args: { subagents: RUNNING_SUBAGENTS, processes: RUNNING_PROCESSES, programs: PROGRAMS },
};
