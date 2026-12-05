import type {
  AvatarHue,
  DynamicIslandAgentIdentity,
  DynamicIslandAttentionEntry,
  DynamicIslandBoard,
  DynamicIslandBoardReply,
  DynamicIslandBoardWorkingItem,
  DynamicIslandPresentation,
} from "@codebot/contracts/ipc";

export type IslandBoardScenario = "idle" | "one" | "six" | "mixed" | "many";

const NOW = Date.now();

function agent(id: string, name: string, hue: AvatarHue): DynamicIslandAgentIdentity {
  return { id, name, avatarSeed: id, avatarHue: hue, avatarColor: null, avatarUrl: null };
}

function minutesAgo(minutes: number): string {
  return new Date(NOW - minutes * 60_000).toISOString();
}

const AGENTS = {
  chief: agent("chief", "Chief", 245),
  research: agent("research", "Research", 185),
  sales: agent("sales-outbound", "Sales Outbound", 280),
  build: agent("build", "Build", 150),
  release: agent("release", "Release Manager", 30),
  design: agent("design", "Design", 320),
  support: agent("support", "Support Inbox", 55),
  finance: agent("finance", "Finance", 100),
  docs: agent("docs", "Docs Writer", 215),
  qa: agent("qa", "QA", 0),
  ops: agent("ops", "Ops", 185),
  data: agent("data", "Data Pipeline", 245),
  legal: agent("legal", "Legal Review", 280),
  social: agent("social", "Social Media", 320),
  recruiting: agent("recruiting", "Recruiting", 55),
  security: agent("security", "Security Audit", 0),
  mobile: agent("mobile", "Mobile App", 150),
  translate: agent("translate", "Translations", 215),
};

function working(
  item: DynamicIslandAgentIdentity,
  task: string,
  minutes: number,
  subagents = 0,
  background = 0,
): DynamicIslandBoardWorkingItem {
  return {
    serverId: "local",
    agent: item,
    task,
    turnId: `turn-${item.id}`,
    startedAt: minutesAgo(minutes),
    subagents,
    background,
  };
}

const WORKING: DynamicIslandBoardWorkingItem[] = [
  working(AGENTS.build, "Running the full test suite before the release tag", 4, 2, 1),
  working(AGENTS.research, "Checking primary sources for the market-size estimate", 12, 3),
  working(AGENTS.sales, "Drafting partner follow-ups for the Berlin leads", 1),
  working(AGENTS.design, "Exporting the onboarding screens in three sizes", 27, 0, 2),
  working(AGENTS.docs, "Updating the self-hosting guide for version 0.48", 72, 1),
  working(AGENTS.data, "Backfilling the usage table from the raw event log", 138, 0, 3),
  working(AGENTS.support, "Answering 14 new support emails", 6),
  working(AGENTS.finance, "Matching November invoices to bank payments", 19, 1),
  working(AGENTS.qa, "Clicking through the sign-up flow on a clean profile", 9, 0, 1),
  working(AGENTS.ops, "Rotating the staging database certificates", 2, 0, 1),
  working(AGENTS.legal, "Comparing the new vendor contract with the template", 33),
  working(AGENTS.translate, "Translating the release notes into 11 languages", 15, 4),
];

const QUESTION: DynamicIslandAttentionEntry = {
  serverId: "local",
  since: minutesAgo(3),
  mode: "question",
  item: {
    requestId: "q-chief",
    agent: AGENTS.chief,
    title: "Choose a source",
    detail: "Which source should I use for the market-size estimate?",
    questions: [
      {
        id: "source",
        header: "Choose a source",
        question: "Which source should I use for the market-size estimate?",
        isSecret: false,
        options: [
          { label: "Official data", description: "Use the latest government dataset" },
          { label: "Industry report", description: "Use the detailed paid report" },
          { label: "Use both", description: "Compare both sources and explain the difference" },
        ],
      },
    ],
  },
};

const APPROVAL: DynamicIslandAttentionEntry = {
  serverId: "local",
  since: minutesAgo(1),
  mode: "approval",
  item: {
    requestId: "a-release",
    agent: AGENTS.release,
    title: "Command needs review",
    detail: "Push the release tag so the build can start.",
    truncated: false,
    approval: {
      kind: "command",
      command: "git push codebot v0.48.0",
      cwd: "~/Projects/codebot",
      reason: "Push the release tag so the build can start.",
      grantRoot: null,
      permissions: null,
    },
  },
};

const FAILED: DynamicIslandAttentionEntry = {
  serverId: "local",
  since: minutesAgo(8),
  mode: "failed",
  item: {
    turnId: "turn-mobile-failed",
    agent: AGENTS.mobile,
    title: "Task failed",
    detail: "The simulator closed before the screenshots were saved.",
  },
};

const TAKEOVER: DynamicIslandAttentionEntry = {
  serverId: "local",
  since: minutesAgo(5),
  mode: "takeover",
  item: {
    requestId: "t-social",
    agent: AGENTS.social,
    title: "Browser step needs you",
    detail: "Sign in to the social account in the browser.",
  },
};

function reply(item: DynamicIslandAgentIdentity, text: string, minutes: number, unreadCount: number) {
  return {
    serverId: "local",
    agent: item,
    messageId: `reply-${item.id}`,
    text,
    createdAt: minutesAgo(minutes),
    unreadCount,
  } satisfies DynamicIslandBoardReply;
}

const REPLIES: DynamicIslandBoardReply[] = [
  reply(AGENTS.security, "The audit is done. I found two medium issues and wrote a fix plan for each.", 2, 1),
  reply(AGENTS.recruiting, "Three candidates accepted the interview slots for Tuesday.", 17, 2),
  reply(AGENTS.chief, "I moved the launch review to Thursday and told the team.", 95, 1),
  reply(AGENTS.finance, "November is closed. Two invoices have no matching payment yet.", 130, 1),
  reply(AGENTS.docs, "The self-hosting guide is ready for review.", 240, 3),
];

const FINISHED = [
  { serverId: "local", agent: AGENTS.mobile, finishedAt: minutesAgo(3) },
  { serverId: "local", agent: AGENTS.translate, finishedAt: minutesAgo(21) },
  { serverId: "local", agent: AGENTS.ops, finishedAt: minutesAgo(39) },
];

export function islandBoard(scenario: IslandBoardScenario): DynamicIslandBoard {
  if (scenario === "one")
    return { attention: [], working: WORKING.slice(0, 1), replies: [], finished: FINISHED.slice(0, 1) };
  if (scenario === "six")
    return { attention: [], working: WORKING.slice(0, 6), replies: [], finished: FINISHED.slice(0, 2) };
  if (scenario === "mixed") {
    return {
      attention: [APPROVAL, QUESTION],
      working: WORKING.slice(0, 4),
      replies: REPLIES.slice(0, 2),
      finished: FINISHED.slice(0, 2),
    };
  }
  if (scenario === "many") {
    return {
      attention: [APPROVAL, QUESTION, TAKEOVER, FAILED],
      working: WORKING,
      replies: REPLIES,
      finished: FINISHED,
    };
  }
  return { attention: [], working: [], replies: [], finished: FINISHED };
}

export function islandBoardPresentation(board: DynamicIslandBoard): DynamicIslandPresentation {
  const first = board.attention[0];
  const remainingCount = Math.max(0, board.attention.length - 1);
  if (first?.mode === "question")
    return { serverId: "local", mode: "question", item: first.item, remainingCount, board };
  if (first?.mode === "approval")
    return { serverId: "local", mode: "approval", item: first.item, remainingCount, board };
  if (first?.mode === "takeover") return { serverId: "local", mode: "takeover", item: first.item, board };
  if (first?.mode === "failed") return { serverId: "local", mode: "failed", item: first.item, board };
  if (board.working.length > 0) {
    return {
      serverId: "local",
      mode: "working",
      working: board.working.slice(0, 3).map(({ agent: item, task, turnId }) => ({ agent: item, task, turnId })),
      board,
    };
  }
  const newest = board.replies[0];
  if (newest) {
    const message = {
      agent: newest.agent,
      messageId: newest.messageId,
      text: newest.text,
      createdAt: newest.createdAt,
    };
    return { serverId: "local", mode: "message", unreadCount: newest.unreadCount, message, board };
  }
  return { serverId: "local", mode: "idle", board };
}

export function resolveIslandBoardAction(board: DynamicIslandBoard, action: { type: string; agentId?: string }) {
  if (action.type === "answer-prompt" || action.type === "respond-approval" || action.type === "dismiss-failure") {
    return { ...board, attention: board.attention.filter((entry) => entry.item.agent.id !== action.agentId) };
  }
  if (action.type === "send-message") {
    return { ...board, replies: board.replies.filter((entry) => entry.agent.id !== action.agentId) };
  }
  return board;
}
