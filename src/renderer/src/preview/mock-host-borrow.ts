import {
  type CodeBotDesktopApi,
  DEFAULT_HOST_BORROW_SETTINGS,
  type HostBorrowOverview,
  type HostBorrowSettings,
  type HostBorrowStatus,
} from "@codebot/contracts/ipc";

export function createMockHostBorrow(): CodeBotDesktopApi["hostBorrow"] {
  let settings: HostBorrowSettings = { ...DEFAULT_HOST_BORROW_SETTINGS, fallback: [] };
  let ruleChosen = false;
  let runningAgentIds = ["agent-preview-member"];
  let accounts: HostBorrowStatus["accounts"] = [
    { provider: "claude", accountId: "a0123456789abcdef", label: "Sam", state: "connected" },
  ];
  let pools: HostBorrowStatus["pools"] = [];
  const overview = (): HostBorrowOverview => ({
    settings: { ...settings, fallback: [...settings.fallback] },
    ruleChosen,
    borrowable: settings.mode !== "never",
    reason: settings.mode === "never" ? "never" : "allowed",
    idleSeconds: 900,
    pausedUntil: null,
    members: [
      {
        memberId: "member-sam",
        name: "Sam",
        fallback: settings.fallback.includes("member-sam"),
        accounts: [...accounts],
        runningAgentIds: [...runningAgentIds],
      },
    ],
  });
  const status = (): HostBorrowStatus => ({
    borrowable: settings.mode !== "never",
    reason: settings.mode === "never" ? "never" : "allowed",
    mode: settings.mode,
    idleMinutes: settings.idleMinutes,
    hours: settings.hours,
    fallback: false,
    accounts: [...accounts],
    pools: [...pools],
  });
  return {
    getStatus: async () => status(),
    setPool: async (input) => {
      pools = [...pools.filter((pool) => pool.provider !== input.provider), input];
      return status();
    },
    removeAccount: async (input) => {
      accounts = accounts.filter((account) => account.accountId !== input.accountId);
      return status();
    },
    getOverview: async () => overview(),
    setSettings: async (next) => {
      settings = { ...next, fallback: [...next.fallback] };
      ruleChosen = true;
      return overview();
    },
    stopAll: async () => {
      const stopped = runningAgentIds.length;
      runningAgentIds = [];
      return { stopped };
    },
  };
}
