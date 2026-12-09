// The composition input of the live view contract: decoding, the user-action rule, and the rule that a remote server never
// gets it (an older server would reject an input type it does not know).
import {
  browserViewInputForHost,
  decodeBrowserViewInputValue,
  isBrowserViewUserAction,
} from "@codebot/contracts/team-protocol/browser-view-v1";
import { describe, expect, it } from "vitest";

describe("composition input of the live view", () => {
  it("decodes composing and committed text", () => {
    expect(decodeBrowserViewInputValue({ type: "ime", text: "にほん", selectionStart: 3, selectionEnd: 3 })).toEqual({
      type: "ime",
      text: "にほん",
      selectionStart: 3,
      selectionEnd: 3,
    });
    expect(decodeBrowserViewInputValue({ type: "ime", text: "日本語", commit: true })).toEqual({
      type: "ime",
      text: "日本語",
      commit: true,
    });
    expect(decodeBrowserViewInputValue({ type: "ime", text: "" })).toEqual({ type: "ime", text: "" });
  });

  it("refuses text that is too long, selections outside the text and a commit that is not a boolean", () => {
    expect(() => decodeBrowserViewInputValue({ type: "ime", text: "a".repeat(1_001) })).toThrow();
    expect(() => decodeBrowserViewInputValue({ type: "ime", text: "ab", selectionStart: 3 })).toThrow();
    expect(() => decodeBrowserViewInputValue({ type: "ime", text: "ab", selectionEnd: -1 })).toThrow();
    expect(() => decodeBrowserViewInputValue({ type: "ime", text: "ab", commit: "yes" })).toThrow();
    expect(() => decodeBrowserViewInputValue({ type: "ime" })).toThrow();
  });

  it("counts as a user action and is not sent to a remote server", () => {
    const input = decodeBrowserViewInputValue({ type: "ime", text: "你好", commit: true });
    expect(isBrowserViewUserAction(input)).toBe(true);
    expect(browserViewInputForHost(input, true, true)).toBeNull();
    expect(browserViewInputForHost(input, true, true, true)).toEqual(input);
    // Other inputs are unchanged.
    const key = decodeBrowserViewInputValue({ type: "key", action: "down", key: "a", code: "KeyA", modifiers: 0 });
    expect(browserViewInputForHost(key, true, true)).toEqual(key);
  });
});
