import { describe, expect, it } from "vitest";
import { requireMainRenderer } from "./main-renderer-sender";

const mainFrame = { url: "codebot-app://app/index.html" };
const window = { isDestroyed: () => false, webContents: { id: 1, mainFrame } };

function call(sender: { id: number }, senderFrame: object | null, current: typeof window | null = window) {
  return () => requireMainRenderer(() => current)({ sender, senderFrame });
}

describe("main renderer sender", () => {
  it("accepts only the main frame of the main window", () => {
    expect(call({ id: 1 }, mainFrame)).not.toThrow();
    expect(call({ id: 2 }, mainFrame)).toThrow("outside the main window");
    expect(call({ id: 1 }, { url: mainFrame.url })).toThrow("outside the main window");
    expect(call({ id: 1 }, null)).toThrow("outside the main window");
    expect(call({ id: 1 }, mainFrame, null)).toThrow("outside the main window");
    expect(call({ id: 1 }, mainFrame, { ...window, isDestroyed: () => true })).toThrow("outside the main window");
  });
});
