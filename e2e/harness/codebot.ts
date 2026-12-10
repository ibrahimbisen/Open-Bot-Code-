import type { CodeBotDesktopApi } from "@codebot/contracts/ipc";
import { errorText, type Json, NOT_IMPLEMENTED_IN_SHELL, NotReady, type PageLike, until } from "./scenario";

declare global {
  interface Window {
    codebot: CodeBotDesktopApi;
  }
}

export interface Message {
  id: string;
  author: string;
  text: string;
  status: string;
  turnId?: string;
  source?: string;
  routine?: { routineId: string; runId: string } | null;
}

export interface Conversation {
  agentId: string;
  threadId: string | null;
  activeTurnId: string | null;
  revision: number;
  messages: Message[];
}

export async function call<T>(page: PageLike, path: string, ...args: Json[]): Promise<T> {
  const result = await page
    .evaluate(
      async ({ path, argsJson }) => {
        const input: Json[] = JSON.parse(argsJson);
        let owner: object = window;
        let target: unknown = window.codebot;
        for (const part of path.split(".")) {
          if (typeof target !== "object" || target === null) throw new Error(`window.codebot has no ${path}.`);
          owner = target;
          target = Object.entries(target).find(([key]) => key === part)?.[1];
        }
        if (typeof target !== "function") throw new Error(`window.codebot.${path} is not a function.`);
        const value = await target.apply(owner, input);
        return JSON.stringify(value === undefined ? null : value);
      },
      { path, argsJson: JSON.stringify(args) },
    )
    .catch((error: unknown) => {
      const missing = NOT_IMPLEMENTED_IN_SHELL.exec(errorText(error));
      throw missing?.[1] ? new NotReady(missing[1]) : error;
    });
  return JSON.parse(result);
}

export async function conversation(page: PageLike, agentId: string): Promise<Conversation> {
  return call<Conversation>(page, "agent.readConversation", agentId);
}

export function replies(snapshot: Conversation): Message[] {
  return snapshot.messages.filter((message) => message.author !== "user" && message.author !== "system");
}

export function normalizeReply(text: string): string {
  return text.replace(/\s*\[done [^\]]+\]\s*$/u, "").trim();
}

export async function sendAndWait(
  page: PageLike,
  agentId: string,
  text: string,
  contains: string,
  timeoutMs: number,
): Promise<{ reply: Message; snapshot: Conversation; ms: number }> {
  const before = await conversation(page, agentId);
  const known = new Set(before.messages.map((message) => message.id));
  const started = Date.now();
  await call(page, "agent.sendMessage", { agentId, text, clientMessageId: crypto.randomUUID() });
  return waitForReply(page, agentId, known, contains, started, timeoutMs);
}

export async function waitForReply(
  page: PageLike,
  agentId: string,
  known: Set<string>,
  contains: string,
  started: number,
  timeoutMs: number,
): Promise<{ reply: Message; snapshot: Conversation; ms: number }> {
  let settledSince: number | null = null;
  const fresh = (value: Conversation) => replies(value).filter((message) => !known.has(message.id));
  const snapshot = await until(
    `a finished reply that contains "${contains}"`,
    () => conversation(page, agentId),
    (value) => {
      const found = fresh(value).some((message) => message.status !== "streaming" && message.text.includes(contains));
      if (found && value.activeTurnId === null) return true;
      const ended = value.activeTurnId === null && fresh(value).some((message) => message.status !== "streaming");
      if (!ended) {
        settledSince = null;
        return false;
      }
      settledSince ??= Date.now();
      if (Date.now() - settledSince < 5_000) return false;
      const last = fresh(value).at(-1);
      throw new Error(`The turn ended without "${contains}": ${last?.status} ${last?.text.slice(0, 300)}`);
    },
    timeoutMs,
    300,
  );
  const reply = fresh(snapshot).find((message) => message.status !== "streaming" && message.text.includes(contains));
  if (!reply) throw new Error("The reply vanished.");
  return { reply, snapshot, ms: Date.now() - started };
}
