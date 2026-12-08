// @vitest-environment node

import type { HiddenReloadAnswer } from "@codebot/contracts/ipc";
import type { WebContents } from "electron";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { hiddenReloadIpcHandlers } from "./hidden-reload-handlers";

const { registrations } = vi.hoisted(() => ({
  registrations: new Map<string, (event: unknown, payload?: unknown) => unknown>(),
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle(channel: string, listener: (event: unknown, payload?: unknown) => unknown) {
      registrations.set(channel, listener);
    },
  },
}));

const MAIN_ID = 1;
const DOCK_ID = 2;
const READY: HiddenReloadAnswer = { requestId: "request-1", blockers: [], memoryMb: 950 };

function register() {
  const answers: HiddenReloadAnswer[] = [];
  const { hiddenReload } = hiddenReloadIpcHandlers({
    isMainWindow: (sender: WebContents) => sender.id === MAIN_ID,
    answer: (answer) => {
      answers.push(answer);
    },
  });
  for (const [name, bind] of Object.entries(hiddenReload)) bind(`hiddenReload:${name}`);
  const call = (senderId: number, payload: unknown) => {
    const listener = registrations.get("hiddenReload:answer");
    if (!listener) throw new Error("No handler for answer.");
    return listener({ senderFrame: { url: "codebot-app://app/index.html" }, sender: { id: senderId } }, payload);
  };
  return { answers, call };
}

beforeEach(() => registrations.clear());

describe("hidden reload handlers", () => {
  it("takes an answer only from the main window", async () => {
    const { answers, call } = register();
    expect(() => call(DOCK_ID, READY)).toThrow("outside the main window");
    await call(MAIN_ID, READY);
    expect(answers).toEqual([READY]);
  });

  it("refuses an unknown blocker, a wrong memory value and an answer without a request", () => {
    const { answers, call } = register();
    expect(() => call(MAIN_ID, { requestId: "request-1", blockers: ["anything"], memoryMb: 950 })).toThrow("invalid");
    expect(() => call(MAIN_ID, { blockers: [], memoryMb: 950 })).toThrow("invalid");
    expect(() => call(MAIN_ID, { requestId: "request-1", blockers: [], memoryMb: -1 })).toThrow("invalid");
    expect(() => call(MAIN_ID, { requestId: "request-1", blockers: [] })).toThrow("invalid");
    expect(answers).toEqual([]);
  });
});
