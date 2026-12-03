import type {
  CodeBotDesktopApi,
  ReplyRuleSettings,
  TurnStepDetails,
  WorkingStyleSettings,
} from "@codebot/contracts/ipc";

export interface MockReplies {
  api: CodeBotDesktopApi["replies"];
  setTurnSteps(details: TurnStepDetails): void;
}

export function createMockReplies(recorded: readonly TurnStepDetails[] = []): MockReplies {
  const settings: ReplyRuleSettings = { rule: null };
  const working: WorkingStyleSettings = { style: null };
  const turns = new Map(recorded.map((details) => [details.turnId, details]));
  return {
    api: {
      getRule: async () => ({ ...settings }),
      setRule: async (change) => {
        settings.rule = change.rule;
        return { ...settings };
      },
      getWorkingStyle: async () => ({ ...working }),
      setWorkingStyle: async (change) => {
        working.style = change.style;
        return { ...working };
      },
      readTurnSteps: async ({ turnId }) => turns.get(turnId) ?? { turnId, steps: [] },
    },
    setTurnSteps: (details) => {
      turns.set(details.turnId, details);
    },
  };
}
