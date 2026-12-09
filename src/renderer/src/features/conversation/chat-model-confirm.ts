import { leadingAddress } from "@codebot/contracts/chat-tag-references";
import { findModelOption } from "@codebot/ui/components/provider-accounts";
import { chatAgentsNeedConfirm, chatModelAgent, confirmChatAgents } from "../model-confirm/model-confirm-state";
import type { ConversationProps, ConversationTarget } from "./conversation-types";

function receivers(props: ConversationProps, target: ConversationTarget, text: string) {
  if (!props.channel) return [props.agent, ...props.agents].filter((agent) => agent?.id === target.agentId).slice(0, 1);
  const mention = leadingAddress(text).mentions[0]?.id;
  const members = props.channel.memberAgentIds();
  return props.agents.filter((agent) => (mention ? agent.id === mention : members.has(agent.id)));
}

export function chatModelConfirm(
  props: ConversationProps,
  target: ConversationTarget | undefined,
  text: string,
): (() => Promise<boolean>) | undefined {
  if (!target) return undefined;
  const agents = receivers(props, target, text).flatMap((agent) =>
    agent
      ? [
          chatModelAgent(
            agent,
            ({ provider, model }) =>
              findModelOption(
                props.memberModelOptions ?? props.modelOptions,
                props.agentStatus.providers,
                provider,
                model,
              )?.name,
          ),
        ]
      : [],
  );
  if (chatAgentsNeedConfirm(target.serverId, agents).length === 0) return undefined;
  return () => confirmChatAgents(target.serverId, agents);
}
