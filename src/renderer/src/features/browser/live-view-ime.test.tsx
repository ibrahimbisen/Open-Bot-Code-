// Input methods in the live view: a hidden textarea takes the focus, and its composition events go to the page as
// composition input (the text still being composed, then the finished text).
import type { BrowserLiveViewEvent, BrowserLiveViewInput } from "@codebot/contracts/ipc";
import BrowserLiveView, { type BrowserViewRuntime } from "@codebot/ui/features/browser/BrowserLiveView";
import { fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";

function mount() {
  const sent: BrowserLiveViewInput[] = [];
  const runtime: BrowserViewRuntime = {
    startLiveView: vi.fn(async () => undefined),
    stopLiveView: vi.fn(async () => undefined),
    dropLiveViewFiles: async () => undefined,
    sendLiveViewInput: async (input) => {
      sent.push(input);
    },
    onLiveViewEvent: (_listener: (event: BrowserLiveViewEvent) => void) => () => undefined,
  };
  const view = render(() => <BrowserLiveView runtime={runtime} tabId="tab-1" active clipboard />);
  const editor = view.container.querySelector("textarea.browser-live-view-ime");
  const canvas = view.container.querySelector("canvas");
  if (!(editor instanceof HTMLTextAreaElement) || !canvas) throw new Error("The live view did not render.");
  return { sent, editor, canvas };
}

const composition = (type: "compositionupdate" | "compositionend", data: string) =>
  new CompositionEvent(type, { data, bubbles: true });

describe("live view input methods", () => {
  it("sends the composing text and then the finished text", () => {
    const { sent, editor } = mount();
    fireEvent(editor, composition("compositionupdate", "ni"));
    fireEvent(editor, composition("compositionupdate", "你"));
    editor.value = "你好";
    fireEvent(editor, composition("compositionend", "你好"));
    expect(sent).toEqual([
      { type: "ime", text: "ni", selectionStart: 2, selectionEnd: 2 },
      { type: "ime", text: "你", selectionStart: 1, selectionEnd: 1 },
      { type: "ime", text: "你好", selectionStart: 2, selectionEnd: 2, commit: true },
    ]);
    expect(editor.value).toBe("");
  });

  it("ends a cancelled composition without committing text", () => {
    const { sent, editor } = mount();
    fireEvent(editor, composition("compositionupdate", "ri"));
    fireEvent(editor, composition("compositionend", ""));
    expect(sent.at(-1)).toEqual({ type: "ime", text: "", selectionStart: 0, selectionEnd: 0 });
  });

  it("does not send the keys the input method consumes, and still sends plain keys", () => {
    const { sent, editor } = mount();
    fireEvent.keyDown(editor, { key: "Process", code: "KeyN", keyCode: 229 });
    fireEvent.keyDown(editor, { key: "Enter", code: "Enter", isComposing: true });
    fireEvent.keyUp(editor, { key: "Process", code: "KeyN", keyCode: 229 });
    expect(sent).toEqual([]);
    fireEvent.keyDown(editor, { key: "a", code: "KeyA" });
    expect(sent.map((input) => (input.type === "key" ? `${input.action}:${input.key}` : input.type))).toEqual([
      "down:a",
      "char:a",
    ]);
  });

  it("moves the focus to the textarea when the page is clicked", () => {
    const { editor, canvas } = mount();
    fireEvent.mouseDown(canvas, { clientX: 40, clientY: 30 });
    expect(editor).toHaveFocus();
  });

  it("plays no typing sound: the keys go to the page", () => {
    const { editor } = mount();
    expect(editor.hasAttribute("data-cuelume-type")).toBe(false);
  });
});

// A page dialog comes and goes by itself (an agent drives the page): it must not take the keys of the message box.
describe("live view page dialogs and the focus", () => {
  function mountWithEvents() {
    let emit: (event: BrowserLiveViewEvent) => void = () => undefined;
    const runtime: BrowserViewRuntime = {
      startLiveView: vi.fn(async () => undefined),
      stopLiveView: vi.fn(async () => undefined),
      dropLiveViewFiles: async () => undefined,
      sendLiveViewInput: async () => undefined,
      onLiveViewEvent: (listener: (event: BrowserLiveViewEvent) => void) => {
        emit = listener;
        return () => undefined;
      },
    };
    const view = render(() => <BrowserLiveView runtime={runtime} tabId="tab-1" active clipboard />);
    const editor = view.container.querySelector("textarea.browser-live-view-ime");
    if (!(editor instanceof HTMLTextAreaElement)) throw new Error("The live view did not render.");
    const dialog = (open: boolean) =>
      emit({
        type: "dialog",
        tabId: "tab-1",
        dialog: open ? { id: "d1", type: "alert", message: "Saved" } : null,
      });
    return { editor, dialog };
  }
  const nextFrame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

  it("leaves the focus in the message box when the page opens and closes a dialog", async () => {
    const { dialog } = mountWithEvents();
    const messageBox = document.createElement("textarea");
    document.body.append(messageBox);
    messageBox.focus();

    dialog(true);
    const ok = await screen.findByRole("button", { name: "OK" });
    // The dialog's own focus move runs on the next frame.
    await nextFrame();
    expect(ok).not.toHaveFocus();
    expect(messageBox).toHaveFocus();

    dialog(false);
    await waitFor(() => expect(ok).not.toBeInTheDocument());
    expect(messageBox).toHaveFocus();
    messageBox.remove();
  });

  it("still focuses the dialog when the person is in the live view", async () => {
    const { editor, dialog } = mountWithEvents();
    editor.focus();
    dialog(true);
    const ok = await screen.findByRole("button", { name: "OK" });
    await waitFor(() => expect(ok).toHaveFocus());
  });
});
