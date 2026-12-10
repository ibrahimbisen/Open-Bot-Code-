// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the stand-in for the Rust database answers with plain JSON.
// biome-ignore-all lint/plugin: the stand-in for the Rust database answers by method name with plain records.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { ConversationMessage } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { afterEach, describe, expect, it } from "vitest";
import { CodeBotDatabase } from "../codebot-database";
import { setThreadsRust, type ThreadsRust } from "../database/threads-route";
import { ConversationRuntime } from "./conversation-runtime";

const AT = "2026-10-01T09:00:00.000Z";
const agent = { id: "ag", name: "Alpha", model: "gpt-5", threadId: "th1", updatedAt: AT, provider: "codex" };

function message(id: string, author: string, text: string, status = "completed"): ConversationMessage {
  return { id, turnId: "t1", author, status, text, createdAt: AT } as ConversationMessage;
}

type PersistInput = Parameters<CodeBotDatabase["persistConversationChanges"]>[0];

function answerOf(database: CodeBotDatabase, method: string, sent: unknown): unknown {
  const params = sent as { threadId: string; messages: ConversationMessage[] };
  if (method === "db:threads.writer.changedMessages")
    return database.changedConversationMessages(params.threadId, params.messages);
  if (method === "db:threads.writer.persistChanges") return database.persistConversationChanges(sent as PersistInput);
  if (method === "db:threads.deletedIds") return [...database.deletedConversationMessageIds(params.threadId)];
  throw new Error(`This test does not answer ${method}.`);
}

function rustLike(database: CodeBotDatabase, calls: string[]): ThreadsRust {
  const bridge: ThreadsRust = {
    call: <T>(method: string, params?: unknown): T => {
      calls.push(method);
      const sent: unknown = JSON.parse(JSON.stringify(params ?? {}));
      setThreadsRust(null);
      try {
        const answer = answerOf(database, method, sent);
        return (answer === undefined ? undefined : JSON.parse(JSON.stringify(answer))) as T;
      } finally {
        setThreadsRust(bridge);
      }
    },
  };
  return bridge;
}

describe("conversation writes with the threads on the Rust database", () => {
  const dirs: string[] = [];

  afterEach(() => {
    setThreadsRust(null);
    for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
  });

  async function open(): Promise<CodeBotDatabase> {
    const dir = mkdtempSync(join(tmpdir(), "codebot-threads-changed-"));
    dirs.push(dir);
    const database = new CodeBotDatabase(dir);
    await Effect.runPromise(database.initialize());
    database.replaceAgents("roster:1", [agent] as never, "agents.synced");
    database.persistConversation(
      {
        agentId: "ag",
        threadId: "th1",
        activeTurnId: "t1",
        revision: 0,
        messages: [message("u1", "user", "Use the tools."), message("a1", "agent", "Wor", "streaming")],
      },
      "conversation.updated",
      {},
    );
    return database;
  }

  it("gives back the caller's own message objects from the changed-message check", async () => {
    const database = await open();
    try {
      const calls: string[] = [];
      setThreadsRust(rustLike(database, calls));
      const written = [
        message("u1", "user", "Use the tools."),
        message("a1", "agent", "Work done."),
        message("n1", "system", "New."),
      ];
      const changed = database.changedConversationMessages("th1", written);
      expect(calls).toEqual(["db:threads.writer.changedMessages"]);
      expect(changed).toHaveLength(2);
      expect(changed[0]).toBe(written[1]);
      expect(changed[1]).toBe(written[2]);
    } finally {
      database.close();
    }
  });

  it("stores the messages that a turn end adds to a cached chat", async () => {
    const database = await open();
    const conversation = new ConversationRuntime(
      { database, get: () => agent } as never,
      () => undefined,
      () => [agent as never],
    );
    try {
      const live = conversation.ensureSnapshot("ag", "th1");
      const calls: string[] = [];
      setThreadsRust(rustLike(database, calls));
      live.activeTurnId = null;
      Object.assign(live.messages[1] as object, { status: "completed", text: "Work done." });
      live.messages.push(message("t1:memory-changes", "system", "Memory: 1 saved, 0 updated, 0 forgotten."));
      conversation.emitConversation(live, "turn.completed", { turnId: "t1", status: "completed" });
      setThreadsRust(null);
      expect(calls).toContain("db:threads.writer.changedMessages");
      expect(calls).toContain("db:threads.writer.persistChanges");
      const stored = database.readConversation("ag", "th1");
      expect(stored.activeTurnId).toBeNull();
      expect(stored.messages.map((each) => [each.id, each.status, each.text])).toEqual([
        ["u1", "completed", "Use the tools."],
        ["a1", "completed", "Work done."],
        ["t1:memory-changes", "completed", "Memory: 1 saved, 0 updated, 0 forgotten."],
      ]);
    } finally {
      conversation.dispose();
      database.close();
    }
  });
});
