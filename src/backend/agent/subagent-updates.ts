import {
  CONVERSATION_SUBAGENT_STEP_LIMIT,
  type ConversationSubagent,
  type ConversationSubagentStatus,
  type ConversationSubagentStep,
  type ConversationSubagentStepKind,
  clampConversationSubagents,
  isConversationSubagents,
} from "@codebot/contracts/ipc";
import { type DynamicRecord, isString } from "@codebot/contracts/runtime-values";
import { isRecord } from "../protocol";

export const SUBAGENTS_UPDATED_METHOD = "turn/subagents/updated";

export function subagentsFromNotification(params: unknown): ConversationSubagent[] | null {
  if (!isRecord(params) || !isConversationSubagents(params.subagents)) return null;
  return clampConversationSubagents(params.subagents);
}

function subagentToolStep(name: string, input: unknown): { kind: ConversationSubagentStepKind; text: string } {
  const fields = isRecord(input) ? input : {};
  const field = (key: string) => (isString(fields[key]) ? fields[key] : "");
  switch (name) {
    case "Read":
    case "NotebookRead":
      return { kind: "read", text: field("file_path") || field("notebook_path") };
    case "Grep":
    case "Glob":
      return { kind: "search", text: field("pattern") };
    case "Edit":
    case "MultiEdit":
    case "Write":
    case "NotebookEdit":
      return { kind: "edit", text: field("file_path") || field("notebook_path") };
    case "Bash":
      return { kind: "command", text: field("command") };
    case "WebSearch":
      return { kind: "web", text: field("query") };
    case "WebFetch":
      return { kind: "web", text: field("url") };
    default:
      return { kind: "tool", text: name };
  }
}

export function pushSubagentStep(subagent: ConversationSubagent, step: ConversationSubagentStep): boolean {
  const text = step.text.trim();
  if (!text) return false;
  const existing = subagent.steps.findIndex((candidate) => candidate.id === step.id);
  if (existing >= 0) subagent.steps[existing] = { ...step, text };
  else subagent.steps.push({ ...step, text });
  if (subagent.steps.length > CONVERSATION_SUBAGENT_STEP_LIMIT)
    subagent.steps.splice(0, subagent.steps.length - CONVERSATION_SUBAGENT_STEP_LIMIT);
  return true;
}

export function pushSubagentReport(subagent: ConversationSubagent, text: string): void {
  const last = subagent.steps.at(-1);
  if (last?.kind === "text" && last.id !== `${subagent.id}:result` && last.text === text.trim()) return;
  pushSubagentStep(subagent, { id: `${subagent.id}:result`, kind: "text", text });
}

export function endSubagent(
  subagent: ConversationSubagent,
  status: Exclude<ConversationSubagentStatus, "running">,
  endedAt: string,
  error: string | null = null,
): boolean {
  if (subagent.status !== "running") return false;
  subagent.status = status;
  subagent.endedAt = endedAt;
  if (error) subagent.error = error;
  return true;
}

interface SubagentTurn {
  subagents: ConversationSubagent[];
  ended: boolean;
}

export interface SubagentCard {
  turnId: string;
  subagents: ConversationSubagent[];
}

export interface SubagentState {
  turns: Map<string, SubagentTurn>;
  finished: Map<string, ConversationSubagent[]>;
  turnOf: Map<string, string>;
  aliases: Map<string, string>;
  runs: Map<string, string>;
  streams: Map<string, Map<string, string>>;
}

export function newSubagentState(): SubagentState {
  return {
    turns: new Map(),
    finished: new Map(),
    turnOf: new Map(),
    aliases: new Map(),
    runs: new Map(),
    streams: new Map(),
  };
}

const CLAUDE_SUBAGENT_TOOLS = new Set(["Agent", "Task"]);
export const CLAUDE_RESUME_SUBAGENT_TOOL = "SendMessage";
export const FINISHED_SUBAGENT_TURN_LIMIT = 40;

export interface SubagentChange {
  turnId: string;
  subagents: ConversationSubagent[];
}

export function subagentChange(state: SubagentState, turnId: string | undefined): SubagentChange | null {
  const turn = turnId ? state.turns.get(turnId) : undefined;
  if (!turnId || !turn) return null;
  const subagents = clampConversationSubagents(turn.subagents) ?? [];
  if (turn.ended && turn.subagents.every((subagent) => subagent.status !== "running")) {
    state.turns.delete(turnId);
    if (turn.subagents.some((subagent) => subagent.taskId)) keepFinishedTurn(state, turnId, turn.subagents);
    for (const subagent of turn.subagents) {
      state.turnOf.delete(subagent.id);
      state.streams.delete(subagent.id);
    }
    for (const [alias, id] of state.aliases) if (!state.turnOf.has(id)) state.aliases.delete(alias);
  }
  return { turnId, subagents };
}

function keepFinishedTurn(state: SubagentState, turnId: string, subagents: ConversationSubagent[]): void {
  state.finished.delete(turnId);
  state.finished.set(turnId, subagents);
  for (const oldest of state.finished.keys()) {
    if (state.finished.size <= FINISHED_SUBAGENT_TURN_LIMIT) break;
    for (const { taskId } of state.finished.get(oldest) ?? []) if (taskId) state.runs.delete(taskId);
    state.finished.delete(oldest);
  }
}

export function restoreSubagentCards(state: SubagentState, cards: unknown): void {
  for (const card of Array.isArray(cards) ? cards.slice(-FINISHED_SUBAGENT_TURN_LIMIT) : []) {
    const subagents = subagentsFromNotification(card);
    if (!subagents || !isRecord(card) || !isString(card.turnId)) continue;
    if (state.turns.has(card.turnId) || state.finished.has(card.turnId)) continue;
    keepFinishedTurn(state, card.turnId, subagents);
  }
}

export function subagentFor(state: SubagentState, id: unknown): ConversationSubagent | undefined {
  if (!isString(id)) return undefined;
  const turnId = state.turnOf.get(id);
  return turnId ? state.turns.get(turnId)?.subagents.find((subagent) => subagent.id === id) : undefined;
}

export function startSubagent(
  state: SubagentState,
  turnId: string,
  subagent: ConversationSubagent,
): SubagentChange | null {
  const turn = state.turns.get(turnId) ?? { subagents: [], ended: false };
  turn.subagents.push(subagent);
  state.turns.set(turnId, turn);
  state.turnOf.set(subagent.id, turnId);
  return subagentChange(state, turnId);
}

export function dropSubagent(state: SubagentState, id: string): SubagentChange | null {
  const turnId = state.turnOf.get(id);
  const turn = turnId ? state.turns.get(turnId) : undefined;
  if (!turnId || !turn) return null;
  turn.subagents = turn.subagents.filter((subagent) => subagent.id !== id);
  state.turnOf.delete(id);
  state.streams.delete(id);
  return subagentChange(state, turnId);
}

export function foldClaudeSubagentCall(
  state: SubagentState,
  turnId: string,
  call: { id: string; name: string; input: unknown },
  now: string,
): SubagentChange | null {
  if (!CLAUDE_SUBAGENT_TOOLS.has(call.name) || state.turnOf.has(call.id)) return null;
  const input = isRecord(call.input) ? call.input : {};
  const agentType = isString(input.subagent_type) ? input.subagent_type : null;
  return startSubagent(state, turnId, {
    id: call.id,
    title: isString(input.description) ? input.description : (agentType ?? ""),
    agentType,
    prompt: isString(input.prompt) ? input.prompt : null,
    status: "running",
    startedAt: now,
    endedAt: null,
    steps: [],
    error: null,
    ...(input.run_in_background === true ? { background: true as const } : {}),
  });
}

export function foldClaudeSubagentMessage(
  state: SubagentState,
  parentToolUseId: string,
  messageId: string,
  message: unknown,
): SubagentChange | null {
  const subagent = subagentFor(state, parentToolUseId);
  if (!subagent || !isRecord(message) || !Array.isArray(message.content)) return null;
  let changed = false;
  message.content.forEach((block, index) => {
    if (!isRecord(block)) return;
    const id = `${messageId}:${index}`;
    const step =
      block.type === "thinking" && isString(block.thinking)
        ? { id, kind: "thinking" as const, text: block.thinking }
        : block.type === "text" && isString(block.text)
          ? { id, kind: "text" as const, text: block.text }
          : block.type === "tool_use" && isString(block.name)
            ? { id: isString(block.id) ? block.id : id, ...subagentToolStep(block.name, block.input) }
            : null;
    if (step && pushSubagentStep(subagent, step)) changed = true;
  });
  return changed ? subagentChange(state, state.turnOf.get(parentToolUseId)) : null;
}

export function foldClaudeSubagentResult(
  state: SubagentState,
  toolUseId: string,
  result: unknown,
  isError: boolean,
  text: string,
  now: string,
): SubagentChange | null {
  const subagent = subagentFor(state, toolUseId);
  if (!subagent) return null;
  if (isError) {
    endSubagent(subagent, "failed", now, text);
    return subagentChange(state, state.turnOf.get(toolUseId));
  }
  if (isRecord(result) && (result.isAsync === true || result.status === "async_launched")) {
    subagent.background = true;
    return null;
  }
  if (subagent.background) return null;
  pushSubagentReport(subagent, claudeResultText(result));
  endSubagent(subagent, "completed", now);
  return subagentChange(state, state.turnOf.get(toolUseId));
}

function claudeResultText(result: unknown): string {
  if (!isRecord(result) || !Array.isArray(result.content)) return "";
  return result.content
    .filter(isRecord)
    .map((part) => (isString(part.text) ? part.text : ""))
    .join("\n");
}

export function foldClaudeTaskMessage(
  state: SubagentState,
  message: unknown,
  now: string,
  resumeTurnId: string | null = null,
): SubagentChange | null {
  if (!isRecord(message) || message.type !== "system" || !isString(message.task_id)) return null;
  const taskId = message.task_id;
  const run = state.runs.get(taskId);
  if (run !== undefined && isString(message.run_id) && message.run_id < run) return null;
  if (message.subtype === "task_started") return startClaudeTask(state, message, taskId, now, resumeTurnId);
  const subagent = subagentFor(state, state.aliases.get(taskId) ?? message.tool_use_id);
  if (!subagent) return null;
  const turnId = state.turnOf.get(subagent.id);
  if (message.subtype === "task_updated") {
    const backgrounded = isRecord(message.patch) && message.patch.is_backgrounded === true;
    if (!backgrounded || subagent.background) return null;
    subagent.background = true;
    return subagentChange(state, turnId);
  }
  if (message.subtype !== "task_notification") return null;
  const summary = isString(message.summary) ? message.summary : "";
  if (message.status === "completed") {
    pushSubagentReport(subagent, summary);
    endSubagent(subagent, "completed", now);
  } else endSubagent(subagent, message.status === "failed" ? "failed" : "stopped", now, summary || null);
  return subagentChange(state, turnId);
}

function startClaudeTask(
  state: SubagentState,
  message: DynamicRecord,
  taskId: string,
  now: string,
  resumeTurnId: string | null,
): SubagentChange | null {
  const local = message.task_type === "local_agent" || message.task_type === undefined;
  const subagent =
    subagentFor(state, state.aliases.get(taskId)) ??
    subagentFor(state, message.tool_use_id) ??
    (local ? reviveFinishedSubagent(state, message, taskId, resumeTurnId !== null) : undefined);
  const newRun = !isString(message.run_id) || message.run_id !== state.runs.get(taskId);
  if (isString(message.run_id) && (subagent || resumeTurnId !== null)) state.runs.set(taskId, message.run_id);
  if (!subagent) return local ? startResumedSubagent(state, message, taskId, now, resumeTurnId) : null;
  state.aliases.set(taskId, subagent.id);
  let changed = false;
  if (local && subagent.taskId !== taskId) {
    subagent.taskId = taskId;
    changed = true;
  }
  if (subagent.status !== "running" && newRun) {
    reopenSubagent(subagent, now);
    changed = true;
  }
  if (message.is_backgrounded === true && !subagent.background) {
    subagent.background = true;
    changed = true;
  }
  return changed ? subagentChange(state, state.turnOf.get(subagent.id)) : null;
}

function reviveFinishedSubagent(
  state: SubagentState,
  message: DynamicRecord,
  taskId: string,
  matchTitle: boolean,
): ConversationSubagent | undefined {
  const title = isString(message.description) ? message.description.replace(/\s+/gu, " ").trim() : "";
  const cards = [
    ...state.finished,
    ...[...state.turns].map(([turnId, turn]): [string, ConversationSubagent[]] => [turnId, turn.subagents]),
  ].reverse();
  const find = (matches: (subagent: ConversationSubagent) => boolean) => {
    for (const [turnId, subagents] of cards) {
      const subagent = subagents.find((candidate) => candidate.status !== "running" && matches(candidate));
      if (subagent) return { turnId, subagents, subagent };
    }
    return undefined;
  };
  const found =
    find((subagent) => subagent.taskId === taskId) ??
    (matchTitle && title ? find((subagent) => !subagent.taskId && subagent.title === title) : undefined);
  if (!found) return undefined;
  if (!state.finished.delete(found.turnId)) return found.subagent;
  state.turns.set(found.turnId, { subagents: found.subagents, ended: true });
  for (const subagent of found.subagents) {
    state.turnOf.set(subagent.id, found.turnId);
    if (subagent.taskId) state.aliases.set(subagent.taskId, subagent.id);
  }
  return found.subagent;
}

function startResumedSubagent(
  state: SubagentState,
  message: DynamicRecord,
  taskId: string,
  now: string,
  turnId: string | null,
): SubagentChange | null {
  if (turnId === null || !isString(message.tool_use_id)) return null;
  state.aliases.set(taskId, message.tool_use_id);
  const agentType = isString(message.subagent_type) ? message.subagent_type : null;
  return startSubagent(state, turnId, {
    id: message.tool_use_id,
    title: isString(message.description) ? message.description : (agentType ?? ""),
    agentType,
    prompt: isString(message.prompt) ? message.prompt : null,
    status: "running",
    startedAt: now,
    endedAt: null,
    steps: [],
    error: null,
    background: true,
    taskId,
  });
}

function reopenSubagent(subagent: ConversationSubagent, now: string): void {
  const reportId = `${subagent.id}:result`;
  for (const step of subagent.steps) if (step.id === reportId) step.id = `${reportId}:${subagent.endedAt ?? now}`;
  subagent.status = "running";
  subagent.startedAt = now;
  subagent.endedAt = null;
  subagent.error = null;
  subagent.background = true;
}

export function endMissingClaudeTasks(state: SubagentState, tasks: readonly unknown[], now: string): SubagentChange[] {
  const live = new Set(tasks.map((task) => (isRecord(task) ? task.task_id : undefined)));
  return [...state.turns].flatMap(([turnId, turn]) => {
    let changed = false;
    for (const subagent of turn.subagents)
      if (subagent.background && subagent.taskId && !live.has(subagent.taskId))
        changed = endSubagent(subagent, "stopped", now) || changed;
    const update = changed ? subagentChange(state, turnId) : null;
    return update ? [update] : [];
  });
}

export function endSubagentTurn(state: SubagentState, turnId: string, now: string): SubagentChange | null {
  const turn = state.turns.get(turnId);
  if (!turn) return null;
  turn.ended = true;
  let changed = false;
  for (const subagent of turn.subagents)
    if (!subagent.background) changed = endSubagent(subagent, "stopped", now) || changed;
  const update = subagentChange(state, turnId);
  return changed ? update : null;
}

export function stopSubagents(state: SubagentState, now: string, turnIds?: ReadonlySet<string>): SubagentChange[] {
  return [...state.turns].flatMap(([turnId, turn]) => {
    if (turnIds && !turnIds.has(turnId)) return [];
    turn.ended = true;
    let changed = false;
    for (const subagent of turn.subagents) changed = endSubagent(subagent, "stopped", now) || changed;
    const update = subagentChange(state, turnId);
    return changed && update ? [update] : [];
  });
}

export function stopRunningSubagents(
  subagents: ConversationSubagent[] | undefined,
  now: string,
  { background, keep }: { background: boolean; keep?: ReadonlySet<string> },
): boolean {
  let changed = false;
  for (const subagent of subagents ?? [])
    if ((background || !subagent.background) && !keep?.has(subagent.id))
      changed = endSubagent(subagent, "stopped", now) || changed;
  return changed;
}

export function foldCodexSubagentItem(
  current: readonly ConversationSubagent[],
  item: DynamicRecord,
  now: string,
): ConversationSubagent[] | null {
  const subagents = current.map((subagent) => ({ ...subagent, steps: [...subagent.steps] }));
  let changed = false;
  const receivers = Array.isArray(item.receiverThreadIds) ? item.receiverThreadIds.filter(isString) : [];
  if (item.tool === "spawnAgent") {
    const prompt = isString(item.prompt) ? item.prompt : null;
    for (const receiver of receivers) {
      if (subagents.some((subagent) => subagent.id === receiver)) continue;
      subagents.push({
        id: receiver,
        title: prompt?.trim().split("\n", 1)[0] ?? "",
        agentType: isString(item.model) ? item.model : null,
        prompt,
        status: "running",
        startedAt: now,
        endedAt: null,
        steps: [],
        error: null,
      });
      changed = true;
    }
    if (item.status === "failed")
      for (const subagent of subagents)
        if (receivers.includes(subagent.id)) changed = endSubagent(subagent, "failed", now) || changed;
  }
  const states = isRecord(item.agentsStates) ? item.agentsStates : {};
  for (const subagent of subagents) {
    const state = states[subagent.id];
    if (!isRecord(state)) continue;
    const message = isString(state.message) ? state.message : "";
    const status = codexSubagentStatus(state.status);
    if (status === "completed") {
      pushSubagentReport(subagent, message);
      changed = endSubagent(subagent, status, now) || changed;
    } else if (status) changed = endSubagent(subagent, status, now, message || null) || changed;
  }
  return changed ? subagents : null;
}

function codexSubagentStatus(status: unknown): Exclude<ConversationSubagentStatus, "running"> | null {
  if (status === "completed") return "completed";
  if (status === "errored" || status === "failed") return "failed";
  if (status === "shutdown" || status === "notFound" || status === "interrupted") return "stopped";
  return null;
}

export function foldCodexChildItem(
  current: readonly ConversationSubagent[],
  childThreadId: string,
  item: DynamicRecord,
): ConversationSubagent[] | null {
  const index = current.findIndex((subagent) => subagent.id === childThreadId && subagent.status === "running");
  const step = index >= 0 ? codexChildStep(item) : null;
  if (!step) return null;
  const subagents = current.map((subagent) => ({ ...subagent, steps: [...subagent.steps] }));
  const subagent = subagents[index];
  return subagent && pushSubagentStep(subagent, step) ? subagents : null;
}

export function endCodexChild(
  current: readonly ConversationSubagent[],
  childThreadId: string,
  turnStatus: string | null,
  now: string,
): ConversationSubagent[] | null {
  const subagents = current.map((subagent) => ({ ...subagent, steps: [...subagent.steps] }));
  const subagent = subagents.find((candidate) => candidate.id === childThreadId);
  const status = turnStatus === "failed" ? "failed" : turnStatus === "interrupted" ? "stopped" : "completed";
  return subagent && endSubagent(subagent, status, now) ? subagents : null;
}

function codexChildStep(item: DynamicRecord): ConversationSubagentStep | null {
  if (!isString(item.id)) return null;
  const id = item.id;
  const field = (record: unknown, key: string) => (isRecord(record) && isString(record[key]) ? record[key] : "");
  const lines = (value: unknown) => (Array.isArray(value) ? value.filter(isString).join("\n") : "");
  switch (item.type) {
    case "commandExecution":
      return { id, kind: "command", text: field(item, "command") };
    case "fileChange":
      return {
        id,
        kind: "edit",
        text: Array.isArray(item.changes) ? item.changes.map((change) => field(change, "path")).join(", ") : "",
      };
    case "webSearch":
      return { id, kind: "web", text: field(item, "query") || field(item.action, "url") };
    case "imageView":
      return { id, kind: "read", text: field(item, "path") };
    case "mcpToolCall":
    case "dynamicToolCall":
      return { id, kind: "tool", text: field(item, "tool") };
    case "agentMessage":
      return { id, kind: "text", text: field(item, "text") };
    case "reasoning":
      return { id, kind: "thinking", text: lines(item.summary) || lines(item.content) };
    default:
      return null;
  }
}
