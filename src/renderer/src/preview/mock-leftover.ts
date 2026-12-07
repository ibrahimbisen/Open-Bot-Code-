import {
  type CodeBotDesktopApi,
  DEFAULT_LEFTOVER_SETTINGS,
  type LeftoverAccount,
  type LeftoverOverview,
  type LeftoverPerson,
} from "@codebot/contracts/ipc";

const HOUR_SECONDS = 3600;

function account(
  provider: LeftoverAccount["provider"],
  accountId: string,
  fiveHourLeft: number,
  weeklyLeft: number,
  weeklyResetHours: number,
): LeftoverAccount {
  const now = Date.now() / 1000;
  return {
    provider,
    accountId,
    label: null,
    fiveHour: { leftPercent: fiveHourLeft, resetsAt: now + 3 * HOUR_SECONDS, windowMinutes: 300 },
    weekly: { leftPercent: weeklyLeft, resetsAt: now + weeklyResetHours * HOUR_SECONDS, windowMinutes: 10_080 },
    matchesRule: weeklyLeft > DEFAULT_LEFTOVER_SETTINGS.minLeftPercent && weeklyResetHours <= 36,
  };
}

export function createMockLeftover(agentIds: () => readonly string[]): CodeBotDesktopApi["leftover"] {
  const people: LeftoverPerson[] = [
    {
      personId: "owner",
      name: "Sam",
      self: true,
      hidden: false,
      accounts: [account("claude", "default", 82, 61, 20), account("codex", "default", 40, 18, 90)],
    },
    {
      personId: "member-ada",
      name: "Ada",
      self: false,
      hidden: false,
      accounts: [account("codex", "default", 95, 74, 30)],
    },
    { personId: "member-noor", name: "Noor", self: false, hidden: true, accounts: [] },
  ];
  let overview: LeftoverOverview = {
    people,
    settings: DEFAULT_LEFTOVER_SETTINGS,
    jobs: [
      {
        id: "job-tests",
        prompt: "Run the test suite and fix flaky tests.",
        agentId: agentIds()[0] ?? "research",
        state: "asking",
        createdAt: new Date().toISOString(),
      },
    ],
    started: [],
  };
  const snapshot = () => structuredClone(overview);
  return {
    overview: async () => snapshot(),
    saveSettings: async (settings) => {
      overview = { ...overview, settings };
      return snapshot();
    },
    addJob: async (input) => {
      overview = {
        ...overview,
        jobs: [
          ...overview.jobs,
          { id: `job-${overview.jobs.length + 1}`, ...input, state: "waiting", createdAt: new Date().toISOString() },
        ],
      };
      return snapshot();
    },
    removeJob: async ({ jobId }) => {
      overview = { ...overview, jobs: overview.jobs.filter((job) => job.id !== jobId) };
      return snapshot();
    },
    startJob: async ({ jobId }) => {
      const job = overview.jobs.find((candidate) => candidate.id === jobId);
      if (!job) return snapshot();
      overview = {
        ...overview,
        jobs: overview.jobs.filter((candidate) => candidate.id !== jobId),
        started: [
          {
            id: job.id,
            prompt: job.prompt,
            agentId: job.agentId,
            provider: "claude",
            accountId: "default",
            taskId: null,
            startedAt: new Date().toISOString(),
          },
          ...overview.started,
        ],
      };
      return snapshot();
    },
  };
}
