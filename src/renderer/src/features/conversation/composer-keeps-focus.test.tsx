// The message box keeps the keyboard while the person types and the app updates around it: the agent list, the
// attachments and a short lock (`disabled`) must not take the focus or the caret away.
import type { DraftAttachment } from "@codebot/contracts/ipc";
import type { ComposerAgent } from "@codebot/ui/data";
import { ComposerEditor } from "@codebot/ui/features/conversation/ComposerEditor";
import { render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { describe, expect, it } from "vitest";

const agent = (id: string, name: string): ComposerAgent => ({
  id,
  name,
  title: "",
  description: "",
  avatarSeed: id,
  avatarHue: null,
  avatarUrl: null,
});

function mount() {
  const [value, setValue] = createSignal("");
  const [agents, setAgents] = createSignal<ComposerAgent[]>([agent("a1", "Ada")]);
  const [attachments, setAttachments] = createSignal<DraftAttachment[]>([]);
  const [disabled, setDisabled] = createSignal(false);
  render(() => (
    <ComposerEditor
      agentId="a1"
      agents={agents()}
      attachments={attachments()}
      value={value()}
      placeholder="Message"
      ariaLabel="Message"
      disabled={disabled()}
      onValueChange={setValue}
      onSubmit={() => undefined}
    />
  ));
  const editor = screen.getByRole("textbox", { name: "Message" });
  const type = (text: string) => {
    for (const data of text) {
      editor.dispatchEvent(
        new InputEvent("beforeinput", { inputType: "insertText", data, bubbles: true, cancelable: true }),
      );
      flush();
    }
  };
  const caretInEditor = () => editor.contains(document.getSelection()?.focusNode ?? null);
  return { editor, value, setAgents, setAttachments, setDisabled, type, caretInEditor };
}

describe("the message box keeps the keyboard while the app updates", () => {
  it("keeps the focus and the caret when the agent list and the attachments change", () => {
    const { editor, value, setAgents, setAttachments, type, caretInEditor } = mount();
    editor.focus();
    type("hello");
    expect(editor).toHaveFocus();

    setAgents([agent("a1", "Ada"), agent("a2", "Bo")]);
    flush();
    setAgents([agent("a2", "Bo"), agent("a1", "Ada (working)")]);
    flush();
    setAttachments([]);
    flush();

    expect(editor).toHaveFocus();
    expect(caretInEditor()).toBe(true);
    type(" world");
    expect(value()).toBe("hello world");
  });

  it("gives the focus and the caret back after a short lock", () => {
    const { editor, value, setDisabled, type, caretInEditor } = mount();
    editor.focus();
    type("abc");

    setDisabled(true);
    flush();
    // WebKit can move the focus away from an element that stops being editable.
    editor.blur();
    expect(editor).not.toHaveFocus();

    setDisabled(false);
    flush();
    expect(editor).toHaveFocus();
    expect(caretInEditor()).toBe(true);
    type("d");
    expect(value()).toBe("abcd");
  });

  it("does not take the focus back from another field after a lock", () => {
    const { editor, setDisabled, type } = mount();
    const other = document.createElement("input");
    document.body.append(other);
    editor.focus();
    type("abc");

    setDisabled(true);
    flush();
    other.focus();
    setDisabled(false);
    flush();

    expect(other).toHaveFocus();
    other.remove();
  });

  it("does not take the focus after a lock when the person was not typing in it", () => {
    const { editor, setDisabled } = mount();
    setDisabled(true);
    flush();
    setDisabled(false);
    flush();
    expect(editor).not.toHaveFocus();
  });
});
