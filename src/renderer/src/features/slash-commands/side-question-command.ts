import type { SlashCommandEntry } from "@codebot/contracts/ipc";

const SIDE_QUESTION_COMMAND = "btw";

const SIDE_QUESTION_COMMAND_TEXT = /^\/btw(?:\s+([\s\S]*))?$/iu;

export function sideQuestionCommandEntry(text: { description: string; argumentHint: string }): SlashCommandEntry {
  return {
    name: SIDE_QUESTION_COMMAND,
    description: text.description,
    argumentHint: text.argumentHint,
    aliases: [],
    source: "host",
    plugin: null,
    kind: "command",
    terminalOnly: false,
    screen: null,
  };
}

export function withSideQuestionCommand(
  commands: readonly SlashCommandEntry[],
  entry: SlashCommandEntry,
): SlashCommandEntry[] {
  return [
    ...commands.filter(
      (command) => command.name !== SIDE_QUESTION_COMMAND && !command.aliases.includes(SIDE_QUESTION_COMMAND),
    ),
    entry,
  ];
}

export function sideQuestionCommandText(text: string): string | null {
  const match = SIDE_QUESTION_COMMAND_TEXT.exec(text.trim());
  return match ? (match[1] ?? "").trim() : null;
}
