import { AppLogo } from "@codebot/brand";
import type { DynamicIslandAgentIdentity } from "@codebot/contracts/ipc";
import {
  ArrowUp,
  Badge,
  Button,
  Check,
  ChevronDown,
  DynamicIsland,
  type DynamicIslandViewState,
  ExternalLink,
  IconButton,
  Input,
  MessageCircle,
  MessageCircleQuestionMark,
  MessageSquareReply,
  Monitor,
  OctagonX,
  Spinner,
  SquareTerminal,
} from "@codebot/ui";
import { AmbientMotion } from "@codebot/ui/ambient-motion";
import { ScrollEdges } from "@codebot/ui/components/ScrollEdges";
import { AgentAvatar } from "@codebot/ui/features/agents/AgentAvatar";
import { RunningSubagents } from "@codebot/ui/features/agents/RunningSubagents";
import type { JSX } from "@solidjs/web";
import { createMemo, createSignal, For, Match, Show, Switch, untrack } from "solid-js";
import {
  attentionLabel,
  attentionText,
  formatAgo,
  formatElapsed,
  type IslandAttention,
  type IslandDashboard,
  type IslandReply,
  type IslandWorking,
} from "./island-dashboard-prototype-fixtures";

export type IslandVariant = "a" | "b" | "c";
export type IslandFocus = "overview" | "urgent";

export interface IslandActions {
  onOpen: (agentId: string) => void;
  onAction: (action: string) => void;
}

interface VariantProps extends IslandActions {
  board: IslandDashboard;
  focus: IslandFocus;
}

const STACK_LIMIT = 4;
const DOT_LIMIT = 8;
const COMPACT_STATUS_WIDTH = 404;

function useBoard(initial: () => IslandDashboard) {
  const [board, setBoard] = createSignal<IslandDashboard>(untrack(initial));
  return {
    board,
    resolve(id: string) {
      setBoard((current) => ({ ...current, needsYou: current.needsYou.filter((item) => item.id !== id) }));
    },
    read(id: string) {
      setBoard((current) => ({ ...current, replies: current.replies.filter((item) => item.id !== id) }));
    },
  };
}

function activeAgents(board: IslandDashboard): DynamicIslandAgentIdentity[] {
  return [...board.needsYou.map((item) => item.agent), ...board.working.map((item) => item.agent)];
}

function islandLabel(board: IslandDashboard): string {
  const parts = [
    board.needsYou.length > 0 ? `${board.needsYou.length} need you` : undefined,
    board.working.length > 0 ? `${board.working.length} working` : undefined,
    board.replies.length > 0 ? `${board.replies.length} new replies` : undefined,
  ].filter(Boolean);
  return parts.length > 0 ? `Agents: ${parts.join(", ")}` : "Agents: nothing is running";
}

function isIdle(board: IslandDashboard): boolean {
  return board.needsYou.length === 0 && board.working.length === 0 && board.replies.length === 0;
}

export function PrototypeIsland(
  props: VariantProps & { variant: IslandVariant; defaultState: DynamicIslandViewState },
): JSX.Element {
  const store = useBoard(() => props.board);
  const [state, setState] = createSignal<DynamicIslandViewState>(untrack(() => props.defaultState));
  const [hovered, setHovered] = createSignal(false);
  const idle = () => isIdle(store.board());
  const actions: IslandActions = {
    onOpen: (agentId) => props.onOpen(agentId),
    onAction: (action) => props.onAction(action),
  };
  return (
    <AmbientMotion when={hovered()}>
      <DynamicIsland
        label={islandLabel(store.board())}
        state={state()}
        onStateChange={(next) => setState(next)}
        displayMode="notch"
        suppressInitialHover
        hoverBehavior="expand"
        onHoverChange={setHovered}
        compactWidth={idle() ? undefined : COMPACT_STATUS_WIDTH}
        class={[
          "codebot-dynamic-island",
          "island-proto",
          `island-proto-${props.variant}`,
          idle() ? "dynamic-island-idle" : "dynamic-island-status",
        ].join(" ")}
        compactLeading={<CompactLeading board={store.board()} variant={props.variant} />}
        compactTrailing={<CompactTrailing board={store.board()} variant={props.variant} />}
        expandedContent={
          <Switch>
            <Match when={props.variant === "a"}>
              <GroupedListPanel
                board={store.board()}
                focus={props.focus}
                {...actions}
                onResolve={store.resolve}
                onRead={store.read}
              />
            </Match>
            <Match when={props.variant === "b"}>
              <AgentGridPanel
                board={store.board()}
                focus={props.focus}
                {...actions}
                onResolve={store.resolve}
                onRead={store.read}
              />
            </Match>
            <Match when={props.variant === "c"}>
              <CardStackPanel
                board={store.board()}
                focus={props.focus}
                {...actions}
                onResolve={store.resolve}
                onRead={store.read}
              />
            </Match>
          </Switch>
        }
      />
    </AmbientMotion>
  );
}

function CompactLeading(props: { board: IslandDashboard; variant: IslandVariant }): JSX.Element {
  const agents = () => activeAgents(props.board);
  const single = () => (agents().length === 1 ? agents()[0] : undefined);
  return (
    <Switch
      fallback={
        <span class="dynamic-island-surface-leading-anchor">
          <AppLogo variant="production" animation="none" class="dynamic-island-surface-logo" />
        </span>
      }
    >
      <Match when={single()}>
        {(agent) => (
          <span class="island-proto-compact-identity">
            <AgentAvatar agent={agent()} motion="hover" class="dynamic-island-surface-avatar" />
            <span class="island-proto-compact-name">{agent().name}</span>
          </span>
        )}
      </Match>
      <Match when={agents().length > 1 && props.variant === "b"}>
        <span class="island-proto-dots">
          <For each={agents().slice(0, DOT_LIMIT)}>
            {(_agent, index) => (
              <span
                class="island-proto-dot"
                data-tone={index() < props.board.needsYou.length ? "attention" : "working"}
              />
            )}
          </For>
          <Show when={agents().length > DOT_LIMIT}>
            <span class="island-proto-more">+{agents().length - DOT_LIMIT}</span>
          </Show>
        </span>
      </Match>
      <Match when={agents().length > 1}>
        <AvatarFan agents={agents()} limit={STACK_LIMIT} fanned={props.variant === "c"} />
      </Match>
      <Match when={props.board.replies[0]}>
        {(reply) => (
          <span class="island-proto-compact-identity">
            <AgentAvatar agent={reply().agent} motion="hover" class="dynamic-island-surface-avatar" />
            <span class="island-proto-compact-name">{reply().agent.name}</span>
          </span>
        )}
      </Match>
    </Switch>
  );
}

function AvatarFan(props: { agents: DynamicIslandAgentIdentity[]; limit: number; fanned?: boolean }): JSX.Element {
  return (
    <span class="island-proto-fan" data-fanned={props.fanned ? "true" : undefined}>
      <For each={props.agents.slice(0, props.limit)}>
        {(agent) => (
          <span class="island-proto-fan-item">
            <AgentAvatar agent={agent} motion="hover" class="dynamic-island-surface-avatar" />
          </span>
        )}
      </For>
      <Show when={props.agents.length > props.limit}>
        <span class="island-proto-more">+{props.agents.length - props.limit}</span>
      </Show>
    </span>
  );
}

function CompactTrailing(props: { board: IslandDashboard; variant: IslandVariant }): JSX.Element {
  const urgent = () => props.board.needsYou[0];
  return (
    <Switch>
      <Match when={urgent()}>
        {(item) => (
          <span class="island-proto-compact-status">
            <AttentionBadge item={item()} />
            <Show when={props.board.needsYou.length > 1}>
              <span class="island-proto-more">+{props.board.needsYou.length - 1}</span>
            </Show>
            <Show when={props.variant !== "a" && props.board.working.length > 0}>
              <span class="island-proto-working-count">
                <span class="island-proto-dot" data-tone="working" />
                {props.board.working.length}
              </span>
            </Show>
          </span>
        )}
      </Match>
      <Match when={props.board.working.length > 0}>
        <span class="island-proto-compact-status">
          <Badge
            variant="success-light"
            class="dynamic-island-surface-status-badge dynamic-island-surface-working-badge"
          >
            <Spinner data-icon="inline-start" size="sm" role="presentation" aria-hidden="true" />
            <span class="dynamic-island-surface-status-badge-label">
              {props.variant === "b" ? `${props.board.working.length} working` : "Working"}
            </span>
          </Badge>
        </span>
      </Match>
      <Match when={props.board.replies.length > 0}>
        <Badge variant="info-light" class="dynamic-island-surface-status-badge dynamic-island-surface-message-badge">
          <MessageCircle data-icon="inline-start" aria-hidden="true" />
          <span class="dynamic-island-surface-status-badge-label">{props.board.replies.length} new</span>
        </Badge>
      </Match>
    </Switch>
  );
}

function AttentionBadge(props: { item: IslandAttention }): JSX.Element {
  return (
    <Badge
      variant={
        props.item.kind === "failed"
          ? "destructive-light"
          : props.item.kind === "question"
            ? "info-light"
            : "warning-light"
      }
      class={[
        "dynamic-island-surface-status-badge",
        props.item.kind === "question"
          ? "dynamic-island-surface-question-badge"
          : props.item.kind === "approval"
            ? "dynamic-island-surface-approval-badge"
            : props.item.kind === "takeover"
              ? "dynamic-island-surface-takeover-badge"
              : "",
      ].join(" ")}
    >
      <AttentionIcon item={props.item} />
      <span class="dynamic-island-surface-status-badge-label">{attentionLabel(props.item)}</span>
    </Badge>
  );
}

function AttentionIcon(props: { item: IslandAttention }): JSX.Element {
  return (
    <Switch>
      <Match when={props.item.kind === "question"}>
        <MessageCircleQuestionMark data-icon="inline-start" aria-hidden="true" />
      </Match>
      <Match when={props.item.kind === "approval"}>
        <Check data-icon="inline-start" aria-hidden="true" />
      </Match>
      <Match when={props.item.kind === "takeover"}>
        <Monitor data-icon="inline-start" aria-hidden="true" />
      </Match>
      <Match when={props.item.kind === "failed"}>
        <OctagonX data-icon="inline-start" aria-hidden="true" />
      </Match>
    </Switch>
  );
}

function WorkCounts(props: { item: IslandWorking }): JSX.Element {
  return (
    <>
      <Show when={props.item.subagents > 0}>
        <RunningSubagents count={props.item.subagents} />
      </Show>
      <Show when={props.item.background > 0}>
        <span
          class="running-subagents"
          role="img"
          aria-label={`${props.item.background} background commands running`}
          title={`${props.item.background} background commands running`}
        >
          <SquareTerminal aria-hidden="true" />
          <span aria-hidden="true">{props.item.background}</span>
        </span>
      </Show>
    </>
  );
}

interface PanelProps extends VariantProps {
  onResolve: (id: string) => void;
  onRead: (id: string) => void;
}

function AttentionBody(props: {
  item: IslandAttention;
  onResolve: (id: string) => void;
  onOpen: (agentId: string) => void;
  onAction: (action: string) => void;
}): JSX.Element {
  const openChat = (
    <Button size="sm" variant="ghost" onClick={() => props.onOpen(props.item.agent.id)}>
      <MessageCircle aria-hidden="true" /> Open chat
    </Button>
  );
  return (
    <div class="island-proto-attention-body">
      <Switch>
        <Match when={props.item.kind === "question" ? props.item : undefined}>
          {(item) => (
            <>
              <fieldset class="island-proto-options" aria-label="Suggested answers">
                <For each={item().options}>
                  {(option) => (
                    <Button
                      size="sm"
                      variant="secondary"
                      onClick={() => {
                        props.onAction(`answer ${item().agent.name}: ${option}`);
                        props.onResolve(item().id);
                      }}
                    >
                      {option}
                    </Button>
                  )}
                </For>
              </fieldset>
              <ReplyField
                label="Or type an answer"
                onSend={(text) => {
                  props.onAction(`answer ${item().agent.name}: ${text}`);
                  props.onResolve(item().id);
                }}
              />
            </>
          )}
        </Match>
        <Match when={props.item.kind === "approval" ? props.item : undefined}>
          {(item) => (
            <>
              <div class="dynamic-island-surface-command">
                <div class="dynamic-island-surface-command-meta">
                  <small>Command</small>
                  <span>~/Projects/codebot</span>
                </div>
                <code title={item().command}>{item().command}</code>
              </div>
              <div class="dynamic-island-surface-actions">
                {openChat}
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => {
                    props.onAction(`decline ${item().command}`);
                    props.onResolve(item().id);
                  }}
                >
                  Decline
                </Button>
                <Button
                  size="sm"
                  onClick={() => {
                    props.onAction(`approve ${item().command}`);
                    props.onResolve(item().id);
                  }}
                >
                  Approve
                </Button>
              </div>
            </>
          )}
        </Match>
        <Match when={props.item.kind === "takeover" ? props.item : undefined}>
          {(item) => (
            <div class="dynamic-island-surface-actions">
              {openChat}
              <Button size="sm" onClick={() => props.onAction(`take over for ${item().agent.name}`)}>
                <Monitor aria-hidden="true" /> Take over
              </Button>
            </div>
          )}
        </Match>
        <Match when={props.item.kind === "failed" ? props.item : undefined}>
          {(item) => (
            <div class="dynamic-island-surface-actions">
              <Button size="sm" variant="ghost" onClick={() => props.onResolve(item().id)}>
                Dismiss
              </Button>
              <Button size="sm" onClick={() => props.onOpen(item().agent.id)}>
                <ExternalLink aria-hidden="true" /> Open details
              </Button>
            </div>
          )}
        </Match>
      </Switch>
    </div>
  );
}

function ReplyField(props: { label: string; onSend: (text: string) => void }): JSX.Element {
  const [draft, setDraft] = createSignal("");
  return (
    <form
      class="dynamic-island-reply"
      onSubmit={(event) => {
        event.preventDefault();
        const text = draft().trim();
        if (!text) return;
        props.onSend(text);
        setDraft("");
      }}
    >
      <Input
        size="sm"
        class="dynamic-island-reply-input"
        value={draft()}
        onValueChange={setDraft}
        placeholder={props.label}
        aria-label={props.label}
        autocomplete="off"
      />
      <IconButton
        type="submit"
        size="icon-xs"
        class="dynamic-island-reply-send"
        label="Send"
        disabled={!draft().trim()}
      >
        <ArrowUp aria-hidden="true" />
      </IconButton>
    </form>
  );
}

function AttentionHeader(props: { item: IslandAttention; open: boolean; onSelect: () => void }): JSX.Element {
  return (
    <Button
      variant="ghost"
      class="island-proto-row island-proto-attention-head"
      data-open={props.open ? "true" : undefined}
      aria-expanded={props.open ? "true" : "false"}
      onClick={() => props.onSelect()}
    >
      <AgentAvatar agent={props.item.agent} motion="hover" class="island-proto-avatar" />
      <span class="island-proto-row-name">{props.item.agent.name}</span>
      <span class="island-proto-row-tag" data-kind={props.item.kind}>
        {attentionLabel(props.item)}
      </span>
      <span class="island-proto-row-task">{attentionText(props.item)}</span>
      <time class="island-proto-row-time" datetime={props.item.since}>
        {formatAgo(props.item.since)}
      </time>
    </Button>
  );
}

function AttentionList(props: PanelProps & { items: IslandAttention[] }): JSX.Element {
  const [openId, setOpenId] = createSignal<string>();
  const open = () => props.items.find((item) => item.id === openId())?.id ?? props.items[0]?.id;
  return (
    <ul class="island-proto-list">
      <For each={props.items}>
        {(item) => (
          <li class="island-proto-attention" data-open={open() === item.id ? "true" : undefined}>
            <AttentionHeader
              item={item}
              open={open() === item.id}
              onSelect={() => (open() === item.id ? props.onOpen(item.agent.id) : setOpenId(item.id))}
            />
            <Show when={open() === item.id}>
              <AttentionBody item={item} onResolve={props.onResolve} onOpen={props.onOpen} onAction={props.onAction} />
            </Show>
          </li>
        )}
      </For>
    </ul>
  );
}

function WorkingRow(props: { item: IslandWorking; onOpen: (agentId: string) => void }): JSX.Element {
  return (
    <li>
      <Button variant="ghost" class="island-proto-row" onClick={() => props.onOpen(props.item.agent.id)}>
        <AgentAvatar agent={props.item.agent} motion="hover" class="island-proto-avatar" />
        <span class="island-proto-row-name">{props.item.agent.name}</span>
        <span class="island-proto-row-counts">
          <WorkCounts item={props.item} />
        </span>
        <span class="island-proto-row-task">{props.item.task}</span>
        <time class="island-proto-row-time" datetime={props.item.startedAt} title="Working for">
          {formatElapsed(props.item.startedAt)}
        </time>
      </Button>
    </li>
  );
}

function ReplyRow(props: {
  item: IslandReply;
  onOpen: (agentId: string) => void;
  onAction: (action: string) => void;
  onRead: (id: string) => void;
}): JSX.Element {
  const [replying, setReplying] = createSignal(false);
  return (
    <li class="island-proto-reply">
      <div class="island-proto-row-group">
        <Button variant="ghost" class="island-proto-row" onClick={() => props.onOpen(props.item.agent.id)}>
          <AgentAvatar agent={props.item.agent} motion="hover" class="island-proto-avatar" />
          <span class="island-proto-row-name">{props.item.agent.name}</span>
          <span class="island-proto-row-counts">
            <Show when={props.item.unread > 1}>
              <span class="island-proto-unread">{props.item.unread}</span>
            </Show>
          </span>
          <span class="island-proto-row-task">{props.item.text}</span>
          <time class="island-proto-row-time" datetime={props.item.at}>
            {formatAgo(props.item.at)}
          </time>
        </Button>
        <IconButton
          variant="ghost"
          size="icon-xs"
          class="island-proto-row-action"
          label={`Reply to ${props.item.agent.name}`}
          aria-expanded={replying() ? "true" : "false"}
          onClick={() => setReplying((value) => !value)}
        >
          <MessageSquareReply aria-hidden="true" />
        </IconButton>
      </div>
      <Show when={replying()}>
        <ReplyField
          label={`Reply to ${props.item.agent.name}`}
          onSend={(text) => {
            props.onAction(`reply ${props.item.agent.name}: ${text}`);
            props.onRead(props.item.id);
          }}
        />
      </Show>
    </li>
  );
}

function FinishedLine(props: { board: IslandDashboard }): JSX.Element {
  return (
    <Show when={props.board.finished.length > 0}>
      <p class="island-proto-finished">
        <Check aria-hidden="true" />
        <span>
          Finished: {props.board.finished.map((item) => `${item.agent.name} ${formatAgo(item.at)}`).join(" · ")}
        </span>
      </p>
    </Show>
  );
}

function SectionHeading(props: { title: string; count: number; tone: "attention" | "working" | "reply" }): JSX.Element {
  return (
    <h3 class="island-proto-heading">
      <span class="island-proto-dot" data-tone={props.tone} />
      {props.title}
      <span class="island-proto-heading-count">{props.count}</span>
    </h3>
  );
}

function IdleSummary(props: { board: IslandDashboard }): JSX.Element {
  return (
    <div class="island-proto-idle">
      <p class="island-proto-idle-title">Nothing is running</p>
      <FinishedLine board={props.board} />
    </div>
  );
}

function ShowAllButton(props: { board: IslandDashboard; onClick: () => void }): JSX.Element {
  return (
    <Button variant="ghost" size="sm" class="island-proto-show-all" onClick={() => props.onClick()}>
      <ChevronDown aria-hidden="true" />
      Show all: {props.board.working.length} working, {props.board.replies.length} new replies
    </Button>
  );
}

function GroupedListPanel(props: PanelProps): JSX.Element {
  const [showAll, setShowAll] = createSignal(untrack(() => props.focus) === "overview");
  return (
    <div class="island-proto-panel">
      <Show when={!isIdle(props.board)} fallback={<IdleSummary board={props.board} />}>
        <ScrollEdges axis="y" class="island-proto-scroll" label="Agent status">
          <Show when={props.board.needsYou.length > 0}>
            <section class="island-proto-section" aria-label="Needs you">
              <SectionHeading title="Needs you" count={props.board.needsYou.length} tone="attention" />
              <AttentionList {...props} items={props.board.needsYou} />
            </section>
          </Show>
          <Show
            when={showAll() || props.board.needsYou.length === 0}
            fallback={<ShowAllButton board={props.board} onClick={() => setShowAll(true)} />}
          >
            <Show when={props.board.working.length > 0}>
              <section class="island-proto-section" aria-label="Working">
                <SectionHeading title="Working" count={props.board.working.length} tone="working" />
                <ul class="island-proto-list">
                  <For each={props.board.working}>{(item) => <WorkingRow item={item} onOpen={props.onOpen} />}</For>
                </ul>
              </section>
            </Show>
            <Show when={props.board.replies.length > 0}>
              <section class="island-proto-section" aria-label="New replies">
                <SectionHeading title="New replies" count={props.board.replies.length} tone="reply" />
                <ul class="island-proto-list">
                  <For each={props.board.replies}>
                    {(item) => (
                      <ReplyRow item={item} onOpen={props.onOpen} onAction={props.onAction} onRead={props.onRead} />
                    )}
                  </For>
                </ul>
              </section>
            </Show>
            <FinishedLine board={props.board} />
          </Show>
        </ScrollEdges>
      </Show>
    </div>
  );
}

type GridEntry =
  | { kind: "attention"; item: IslandAttention }
  | { kind: "working"; item: IslandWorking }
  | { kind: "reply"; item: IslandReply };

function gridEntries(board: IslandDashboard): GridEntry[] {
  return [
    ...board.needsYou.map((item): GridEntry => ({ kind: "attention", item })),
    ...board.working.map((item): GridEntry => ({ kind: "working", item })),
    ...board.replies.map((item): GridEntry => ({ kind: "reply", item })),
  ];
}

function entryKey(entry: GridEntry): string {
  return `${entry.kind}:${entry.item.agent.id}`;
}

function entryNote(entry: GridEntry): string {
  if (entry.kind === "working") return formatElapsed(entry.item.startedAt);
  if (entry.kind === "reply") return "New";
  return attentionLabel(entry.item);
}

function GridSummary(props: { board: IslandDashboard }): JSX.Element {
  return (
    <p class="island-proto-summary">
      <Show when={props.board.needsYou.length > 0}>
        <span data-tone="attention">{props.board.needsYou.length} need you</span>
      </Show>
      <Show when={props.board.working.length > 0}>
        <span data-tone="working">{props.board.working.length} working</span>
      </Show>
      <Show when={props.board.replies.length > 0}>
        <span data-tone="reply">{props.board.replies.length} new replies</span>
      </Show>
    </p>
  );
}

function AgentGridPanel(props: PanelProps): JSX.Element {
  const entries = createMemo(() => gridEntries(props.board));
  const [selected, setSelected] = createSignal<string>();
  const [showGrid, setShowGrid] = createSignal(untrack(() => props.focus) === "overview");
  const current = () => entries().find((entry) => entryKey(entry) === selected()) ?? entries()[0];
  const selectedKey = () => {
    const entry = current();
    return entry ? entryKey(entry) : undefined;
  };
  return (
    <div class="island-proto-panel">
      <Show when={!isIdle(props.board)} fallback={<IdleSummary board={props.board} />}>
        <GridSummary board={props.board} />
        <Show
          when={showGrid() || props.board.needsYou.length === 0}
          fallback={<ShowAllButton board={props.board} onClick={() => setShowGrid(true)} />}
        >
          <ScrollEdges axis="y" class="island-proto-grid-scroll" label="Active agents">
            <ul class="island-proto-grid">
              <For each={entries()}>
                {(entry) => (
                  <li>
                    <Button
                      variant="ghost"
                      class="island-proto-tile"
                      data-tone={entry.kind}
                      aria-current={selectedKey() === entryKey(entry) ? "true" : undefined}
                      aria-label={`${entry.item.agent.name}, ${entryNote(entry)}`}
                      onPointerEnter={() => setSelected(entryKey(entry))}
                      onFocus={() => setSelected(entryKey(entry))}
                      onClick={() =>
                        selectedKey() === entryKey(entry) && entry.kind === "working"
                          ? props.onOpen(entry.item.agent.id)
                          : setSelected(entryKey(entry))
                      }
                    >
                      <span class="island-proto-tile-avatar">
                        <AgentAvatar agent={entry.item.agent} motion="hover" class="island-proto-tile-image" />
                        <Show when={entry.kind === "working" && entry.item.subagents > 0}>
                          <span class="island-proto-tile-count">
                            {entry.kind === "working" ? entry.item.subagents : 0}
                          </span>
                        </Show>
                      </span>
                      <span class="island-proto-tile-name">{entry.item.agent.name}</span>
                      <span class="island-proto-tile-note">{entryNote(entry)}</span>
                    </Button>
                  </li>
                )}
              </For>
            </ul>
          </ScrollEdges>
        </Show>
        <Show keyed when={current()}>
          {(entry) => (
            <section class="island-proto-detail" aria-label={`${entry.item.agent.name} details`}>
              <Switch>
                <Match when={entry.kind === "attention" ? entry.item : undefined}>
                  {(item) => (
                    <>
                      <AttentionHeader item={item()} open onSelect={() => props.onOpen(item().agent.id)} />
                      <AttentionBody
                        item={item()}
                        onResolve={props.onResolve}
                        onOpen={props.onOpen}
                        onAction={props.onAction}
                      />
                    </>
                  )}
                </Match>
                <Match when={entry.kind === "working" ? entry.item : undefined}>
                  {(item) => (
                    <ul class="island-proto-list">
                      <WorkingRow item={item()} onOpen={props.onOpen} />
                    </ul>
                  )}
                </Match>
                <Match when={entry.kind === "reply" ? entry.item : undefined}>
                  {(item) => (
                    <ul class="island-proto-list">
                      <ReplyRow item={item()} onOpen={props.onOpen} onAction={props.onAction} onRead={props.onRead} />
                    </ul>
                  )}
                </Match>
              </Switch>
            </section>
          )}
        </Show>
        <FinishedLine board={props.board} />
      </Show>
    </div>
  );
}

function CardStackPanel(props: PanelProps): JSX.Element {
  const [front, setFront] = createSignal(0);
  const [open, setOpen] = createSignal<"working" | "replies" | undefined>(
    untrack(() => (props.board.needsYou.length === 0 ? "working" : undefined)),
  );
  const urgent = () => props.board.needsYou[Math.min(front(), props.board.needsYou.length - 1)];
  const behind = () => Math.min(2, props.board.needsYou.length - 1);
  const longest = () =>
    props.board.working.reduce<IslandWorking | undefined>(
      (oldest, item) => (!oldest || Date.parse(item.startedAt) < Date.parse(oldest.startedAt) ? item : oldest),
      undefined,
    );
  const toggle = (group: "working" | "replies") => setOpen((value) => (value === group ? undefined : group));
  return (
    <div class="island-proto-panel">
      <Show when={!isIdle(props.board)} fallback={<IdleSummary board={props.board} />}>
        <ScrollEdges axis="y" class="island-proto-scroll" label="Agent status">
          <div class="island-proto-cards">
            <Show keyed when={urgent()}>
              {(item) => (
                <section class="island-proto-card-stack" data-behind={behind()} aria-label="Needs you">
                  <div class="island-proto-card" data-tone="attention">
                    <AttentionHeader item={item} open onSelect={() => props.onOpen(item.agent.id)} />
                    <AttentionBody
                      item={item}
                      onResolve={props.onResolve}
                      onOpen={props.onOpen}
                      onAction={props.onAction}
                    />
                    <Show when={props.board.needsYou.length > 1}>
                      <div class="island-proto-card-pager">
                        <span>
                          Request {Math.min(front(), props.board.needsYou.length - 1) + 1} of{" "}
                          {props.board.needsYou.length}
                        </span>
                        <Button
                          size="sm"
                          variant="ghost"
                          onClick={() => setFront((value) => (value + 1) % props.board.needsYou.length)}
                        >
                          Next request
                        </Button>
                      </div>
                    </Show>
                  </div>
                </section>
              )}
            </Show>
            <Show when={props.board.working.length > 0}>
              <section
                class="island-proto-card island-proto-stack"
                data-open={open() === "working" ? "true" : undefined}
              >
                <Button
                  variant="ghost"
                  class="island-proto-stack-head"
                  aria-expanded={open() === "working" ? "true" : "false"}
                  onClick={() => toggle("working")}
                >
                  <AvatarFan agents={props.board.working.map((item) => item.agent)} limit={STACK_LIMIT} fanned />
                  <span class="island-proto-stack-title">{props.board.working.length} working</span>
                  <Show when={longest()}>
                    {(item) => (
                      <span class="island-proto-stack-meta">
                        longest: {item().agent.name}, {formatElapsed(item().startedAt)}
                      </span>
                    )}
                  </Show>
                  <ChevronDown aria-hidden="true" class="island-proto-stack-chevron" />
                </Button>
                <Show when={open() === "working"}>
                  <ul class="island-proto-list">
                    <For each={props.board.working}>{(item) => <WorkingRow item={item} onOpen={props.onOpen} />}</For>
                  </ul>
                </Show>
              </section>
            </Show>
            <Show when={props.board.replies.length > 0}>
              <section
                class="island-proto-card island-proto-stack"
                data-open={open() === "replies" ? "true" : undefined}
              >
                <Button
                  variant="ghost"
                  class="island-proto-stack-head"
                  aria-expanded={open() === "replies" ? "true" : "false"}
                  onClick={() => toggle("replies")}
                >
                  <AvatarFan agents={props.board.replies.map((item) => item.agent)} limit={STACK_LIMIT} fanned />
                  <span class="island-proto-stack-title">{props.board.replies.length} new replies</span>
                  <span class="island-proto-stack-meta">
                    {props.board.replies[0]?.agent.name}: {props.board.replies[0]?.text}
                  </span>
                  <ChevronDown aria-hidden="true" class="island-proto-stack-chevron" />
                </Button>
                <Show when={open() === "replies"}>
                  <ul class="island-proto-list">
                    <For each={props.board.replies}>
                      {(item) => (
                        <ReplyRow item={item} onOpen={props.onOpen} onAction={props.onAction} onRead={props.onRead} />
                      )}
                    </For>
                  </ul>
                </Show>
              </section>
            </Show>
          </div>
          <FinishedLine board={props.board} />
        </ScrollEdges>
      </Show>
    </div>
  );
}
