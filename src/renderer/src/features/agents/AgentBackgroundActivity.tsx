import {
  type BackgroundProcess,
  CONVERSATION_SUBAGENTS_ITEM_TYPE,
  type ConversationSubagent,
} from "@codebot/contracts/ipc";
import { BackgroundActivityPanel } from "@codebot/ui/features/agents/BackgroundActivity";
import { createMemo, createSignal, onSettled, untrack } from "solid-js";
import { useTurns } from "../../turns";
import { canManageStorage, serverHasBackgroundProcesses } from "../files/storage-usage";
import { useServers } from "../servers/servers-context";
import { useSubagentLists } from "./agent-activity";
import { agentsPort } from "./agents-port";
import { backgroundSubagents, newestFirst } from "./background-activity";

const EARLIER_PAGE_SIZE = 50;

export function AgentBackgroundActivity(props: { agentId: string }) {
  const { backgroundProcesses } = useTurns();
  const { activeServer } = useServers();
  const subagentLists = useSubagentLists();
  const [earlier, setEarlier] = createSignal<ConversationSubagent[][]>([]);
  const [programs, setPrograms] = createSignal<BackgroundProcess[]>([]);
  onSettled(() => {
    let current = true;
    const agentId = untrack(() => props.agentId);
    agentsPort()
      .agent.readConversationPage({ agentId, anchor: { type: "latest" }, limit: EARLIER_PAGE_SIZE })
      .then((page) => {
        if (!current) return;
        setEarlier(
          page.messages.flatMap((message) =>
            message.itemType === CONVERSATION_SUBAGENTS_ITEM_TYPE && message.subagents ? [message.subagents] : [],
          ),
        );
      })
      .catch(() => undefined);
    const server = untrack(activeServer);
    if (
      serverHasBackgroundProcesses(server) &&
      canManageStorage(server) &&
      (server.kind === "local" || server.state === "online")
    )
      agentsPort()
        .backgroundProcesses.list(server.id)
        .then((listed) => {
          if (current) setPrograms((listed ?? []).filter((program) => program.agentId === agentId));
        })
        .catch(() => undefined);
    return () => {
      current = false;
    };
  });
  const subagents = createMemo(() => backgroundSubagents([...earlier(), ...subagentLists(props.agentId)]));
  const processes = createMemo(() => newestFirst(backgroundProcesses()[props.agentId] ?? []));
  return <BackgroundActivityPanel subagents={subagents()} processes={processes()} programs={programs()} />;
}
