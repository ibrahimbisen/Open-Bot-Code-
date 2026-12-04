import type { AvatarHue, DynamicIslandAgentIdentity } from "@codebot/contracts/ipc";

export const ISLAND_NOW = Date.parse("2026-12-04T10:42:00.000Z");

export type IslandAttention =
  | {
      kind: "question";
      id: string;
      agent: DynamicIslandAgentIdentity;
      question: string;
      options: string[];
      since: string;
    }
  | {
      kind: "approval";
      id: string;
      agent: DynamicIslandAgentIdentity;
      title: string;
      command: string;
      since: string;
    }
  | { kind: "takeover"; id: string; agent: DynamicIslandAgentIdentity; detail: string; since: string }
  | { kind: "failed"; id: string; agent: DynamicIslandAgentIdentity; detail: string; since: string };

export interface IslandWorking {
  agent: DynamicIslandAgentIdentity;
  task: string;
  startedAt: string;
  subagents: number;
  background: number;
}

export interface IslandReply {
  id: string;
  agent: DynamicIslandAgentIdentity;
  text: string;
  at: string;
  unread: number;
}

export interface IslandFinished {
  agent: DynamicIslandAgentIdentity;
  task: string;
  at: string;
  tookMinutes: number;
}

export interface IslandDashboard {
  needsYou: IslandAttention[];
  working: IslandWorking[];
  replies: IslandReply[];
  finished: IslandFinished[];
}

export type IslandScenario = "idle" | "one" | "six" | "mixed" | "many";

export const ISLAND_SCENARIOS: Record<IslandScenario, string> = {
  idle: "Idle",
  one: "1 working",
  six: "6 working",
  mixed: "2 need you, 4 working, 2 replies",
  many: "Many agents",
};

function agent(id: string, name: string, hue: AvatarHue): DynamicIslandAgentIdentity {
  return { id, name, avatarSeed: id, avatarHue: hue, avatarColor: null, avatarUrl: null };
}

const A = {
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

function minutesAgo(minutes: number): string {
  return new Date(ISLAND_NOW - minutes * 60_000).toISOString();
}

const WORKING: IslandWorking[] = [
  {
    agent: A.build,
    task: "Running the full test suite before the release tag",
    startedAt: minutesAgo(4),
    subagents: 2,
    background: 1,
  },
  {
    agent: A.research,
    task: "Checking primary sources for the market-size estimate",
    startedAt: minutesAgo(12),
    subagents: 3,
    background: 0,
  },
  {
    agent: A.sales,
    task: "Drafting partner follow-ups for the Berlin leads",
    startedAt: minutesAgo(1),
    subagents: 0,
    background: 0,
  },
  {
    agent: A.design,
    task: "Exporting the onboarding screens in three sizes",
    startedAt: minutesAgo(27),
    subagents: 0,
    background: 2,
  },
  {
    agent: A.docs,
    task: "Updating the self-hosting guide for version 0.48",
    startedAt: minutesAgo(72),
    subagents: 1,
    background: 0,
  },
  {
    agent: A.data,
    task: "Backfilling the usage table from the raw event log",
    startedAt: minutesAgo(138),
    subagents: 0,
    background: 3,
  },
  { agent: A.support, task: "Answering 14 new support emails", startedAt: minutesAgo(6), subagents: 0, background: 0 },
  {
    agent: A.finance,
    task: "Matching November invoices to bank payments",
    startedAt: minutesAgo(19),
    subagents: 1,
    background: 0,
  },
  {
    agent: A.qa,
    task: "Clicking through the sign-up flow on a clean profile",
    startedAt: minutesAgo(9),
    subagents: 0,
    background: 1,
  },
  {
    agent: A.ops,
    task: "Rotating the staging database certificates",
    startedAt: minutesAgo(2),
    subagents: 0,
    background: 1,
  },
  {
    agent: A.legal,
    task: "Comparing the new vendor contract with the template",
    startedAt: minutesAgo(33),
    subagents: 0,
    background: 0,
  },
  {
    agent: A.translate,
    task: "Translating the release notes into 11 languages",
    startedAt: minutesAgo(15),
    subagents: 4,
    background: 0,
  },
];

const QUESTION: IslandAttention = {
  kind: "question",
  id: "q-research",
  agent: A.chief,
  question: "Which source should I use for the market-size estimate?",
  options: ["Official data", "Industry report", "Use both"],
  since: minutesAgo(3),
};

const APPROVAL: IslandAttention = {
  kind: "approval",
  id: "a-release",
  agent: A.release,
  title: "Run a command",
  command: "git push codebot v0.48.0",
  since: minutesAgo(1),
};

const FAILED: IslandAttention = {
  kind: "failed",
  id: "f-mobile",
  agent: A.mobile,
  detail: "The simulator closed before the screenshots were saved.",
  since: minutesAgo(8),
};

const TAKEOVER: IslandAttention = {
  kind: "takeover",
  id: "t-social",
  agent: A.social,
  detail: "Sign in to the social account in the browser.",
  since: minutesAgo(5),
};

const REPLIES: IslandReply[] = [
  {
    id: "r-security",
    agent: A.security,
    text: "The audit is done. I found two medium issues and wrote a fix plan for each.",
    at: minutesAgo(2),
    unread: 1,
  },
  {
    id: "r-recruiting",
    agent: A.recruiting,
    text: "Three candidates accepted the interview slots for Tuesday.",
    at: minutesAgo(17),
    unread: 2,
  },
  {
    id: "r-chief",
    agent: A.chief,
    text: "I moved the launch review to Thursday and told the team.",
    at: minutesAgo(48),
    unread: 1,
  },
];

const FINISHED: IslandFinished[] = [
  { agent: A.mobile, task: "Built the iOS preview", at: minutesAgo(3), tookMinutes: 11 },
  { agent: A.translate, task: "Translated the changelog", at: minutesAgo(21), tookMinutes: 6 },
  { agent: A.ops, task: "Restarted the staging server", at: minutesAgo(39), tookMinutes: 2 },
];

export function islandDashboard(scenario: IslandScenario): IslandDashboard {
  if (scenario === "one")
    return { needsYou: [], working: WORKING.slice(0, 1), replies: [], finished: FINISHED.slice(0, 1) };
  if (scenario === "six")
    return { needsYou: [], working: WORKING.slice(0, 6), replies: [], finished: FINISHED.slice(0, 2) };
  if (scenario === "mixed") {
    return {
      needsYou: [QUESTION, APPROVAL],
      working: WORKING.slice(0, 4),
      replies: REPLIES.slice(0, 2),
      finished: FINISHED.slice(0, 2),
    };
  }
  if (scenario === "many") {
    return { needsYou: [QUESTION, APPROVAL, FAILED, TAKEOVER], working: WORKING, replies: REPLIES, finished: FINISHED };
  }
  return { needsYou: [], working: [], replies: [], finished: FINISHED };
}

export function formatElapsed(startedAt: string): string {
  const minutes = Math.max(0, Math.floor((ISLAND_NOW - Date.parse(startedAt)) / 60_000));
  if (minutes < 1) return "<1m";
  if (minutes < 60) return `${minutes}m`;
  const rest = minutes % 60;
  return rest === 0 ? `${Math.floor(minutes / 60)}h` : `${Math.floor(minutes / 60)}h ${rest}m`;
}

export function formatAgo(at: string): string {
  const minutes = Math.max(0, Math.floor((ISLAND_NOW - Date.parse(at)) / 60_000));
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes}m ago`;
  return new Date(at).toLocaleTimeString("en", { hour: "numeric", minute: "2-digit", timeZone: "UTC" });
}

const ATTENTION_LABELS: Record<IslandAttention["kind"], string> = {
  question: "Asks",
  approval: "Approve",
  takeover: "Browser",
  failed: "Failed",
};

export function attentionLabel(item: IslandAttention): string {
  return ATTENTION_LABELS[item.kind];
}

export function attentionText(item: IslandAttention): string {
  if (item.kind === "question") return item.question;
  if (item.kind === "approval") return item.title;
  return item.detail;
}
