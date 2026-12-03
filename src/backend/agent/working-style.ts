import { type AgentProviderId, agentProviderDescriptor } from "@codebot/contracts/agent-providers";
import { redactText } from "@codebot/logging";

export type WorkingStylePlace = "own-chat" | "person-thread";

const TASK_REPORT = "A task report is a result to check, not a new task to hand out.";

export function workingStyleInstruction(style: string, provider: AgentProviderId, place: WorkingStylePlace): string[] {
  const how = backgroundWork(provider, place);
  const text = redactText(style.trim());
  if (!text || !how) return [];
  return [
    "Working style, from the person who runs this CodeBot. Where the delegation, codebot.start_task and finish-your-work guidance here differs from it, follow the working style:",
    "<working_style>",
    text.replaceAll("<", "\\u003c"),
    "</working_style>",
    `${how} ${TASK_REPORT} Small steps that this answer needs, such as one lookup, are yours to do, and so is work that only this chat can do, such as Computer Use. Use your own subagents and tasks for this, not teammates, unless the work needs a teammate. The rules here for approvals, sends, payments, secrets and safety checks stay as they are: when handed-out work needs an approval, ask the user in this chat. The working style does not apply in a routine run, in a turn that answers an external chat, or when you are yourself a subagent or a task: then do the work yourself.`,
  ];
}

function backgroundWork(provider: AgentProviderId, place: WorkingStylePlace): string | null {
  const ownSubagents = provider === "claude";
  if (place === "person-thread")
    return ownSubagents
      ? "In this chat, a background subagent is an Agent call with run_in_background: it goes on after your turn ends, and its result wakes you here. A foreground subagent holds the chat. codebot.start_task works only in your main chat."
      : null;
  if (!agentProviderDescriptor(provider).concurrentTurns) return null;
  const task =
    "codebot.start_task runs beside this chat and sends its result here as a task report; tasks above your task limit wait in line.";
  return ownSubagents
    ? `In this chat, a background subagent is a task or an Agent call with run_in_background, never a foreground one, which holds the chat. ${task} Prefer a task for long work: it survives a restart of your session, and the user can follow it in its tab.`
    : `In this chat, a background subagent is a CodeBot task: ${task} A provider subagent that you wait for holds the chat.`;
}
