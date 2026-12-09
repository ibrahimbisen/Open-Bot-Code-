import type { AppTranslate } from "@codebot/i18n";
import { Effect } from "effect";
import { type BrowserWindow, dialog } from "electron";
import { AgentDockFailed, type AgentDockModelQuestion } from "./agent-dock-window";

export function createAgentDockModelQuestion(options: {
  translate: AppTranslate;
  ensureMainWindow: () => Promise<BrowserWindow>;
  presentMainWindow: (window: BrowserWindow) => void;
}): (agents: readonly AgentDockModelQuestion[]) => Effect.Effect<boolean, AgentDockFailed> {
  return (agents) =>
    Effect.tryPromise({
      try: async (signal) => {
        const [first] = agents;
        if (!first) return true;
        const window = await options.ensureMainWindow();
        if (signal.aborted || window.isDestroyed()) return false;
        options.presentMainWindow(window);
        const single = agents.length === 1;
        const { response } = await dialog.showMessageBox(window, {
          type: "warning",
          message: options.translate(single ? "agent.modelConfirm.chatTitle" : "agent.modelConfirm.channelTitle"),
          detail: single
            ? options.translate("agent.modelConfirm.chatDescription", { agent: first.name, model: first.model })
            : options.translate("agent.modelConfirm.channelDescription", {
                agents: agents.map((agent) => `${agent.name} (${agent.model})`).join(", "),
              }),
          buttons: [options.translate("agent.modelConfirm.chat"), options.translate("common.cancel")],
          defaultId: 1,
          cancelId: 1,
          noLink: true,
          signal,
        });
        return !signal.aborted && response === 0;
      },
      catch: (cause) => new AgentDockFailed({ cause }),
    });
}
