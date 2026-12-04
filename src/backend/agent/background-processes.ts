import { open } from "node:fs/promises";
import { isAbsolute } from "node:path";
import {
  AGENT_BACKGROUND_PROCESS_AGENT_LIMIT,
  AGENT_BACKGROUND_PROCESS_LIMIT,
  type AgentBackgroundProcess,
  type AgentBackgroundProcessStatus,
  clampAgentBackgroundProcess,
  isAgentBackgroundProcesses,
} from "@codebot/contracts/ipc";
import { type DynamicRecord, isString } from "@codebot/contracts/runtime-values";
import { redactText } from "@codebot/logging";
import { Effect } from "effect";
import { isRecord } from "../protocol";

export const BACKGROUND_PROCESS_UPDATED_METHOD = "codebot/background-process";

export type BackgroundProcess = Omit<AgentBackgroundProcess, "agentId">;

interface ProcessStart {
  kind: string;
  title: string;
  command: string | null;
}

export interface BackgroundProcessState {
  processes: Map<string, BackgroundProcess>;
  pending: Map<string, ProcessStart>;
  commands: Map<string, string>;
  outputFiles: Map<string, string>;
}

const SUBAGENT_TASK_TYPE = "local_agent";
const COMMAND_TOOLS = new Set(["Bash", "Monitor"]);
const PENDING_LIMIT = 50;
const FINISHED_LIMIT = 20;
const EXIT_CODE = /\bexit code (-?\d+)/u;
const OUTPUT_TAIL_BYTES = 4_096;
const OUTPUT_FILE_SUFFIX = ".output";

export function newBackgroundProcessState(): BackgroundProcessState {
  return { processes: new Map(), pending: new Map(), commands: new Map(), outputFiles: new Map() };
}

export function noteClaudeProcessCommand(
  state: BackgroundProcessState,
  call: { id: string; name: string; input: unknown },
): void {
  if (!COMMAND_TOOLS.has(call.name) || !isRecord(call.input) || !isString(call.input.command)) return;
  keepBounded(state.commands, call.id, call.input.command, PENDING_LIMIT);
}

function isProcessTask(task: DynamicRecord): boolean {
  return (
    isString(task.task_type) &&
    task.task_type !== SUBAGENT_TASK_TYPE &&
    task.ambient !== true &&
    task.skip_transcript !== true
  );
}

function processStart(state: BackgroundProcessState, task: DynamicRecord): ProcessStart {
  const command = isString(task.tool_use_id) ? (state.commands.get(task.tool_use_id) ?? null) : null;
  return {
    kind: isString(task.task_type) ? task.task_type : "",
    title: isString(task.description) ? task.description : "",
    command,
  };
}

export function foldClaudeProcessMessage(
  state: BackgroundProcessState,
  message: unknown,
  now: string,
): BackgroundProcess[] {
  if (!isRecord(message) || message.type !== "system") return [];
  if (message.subtype === "background_tasks_changed") return foldLiveTasks(state, message.tasks, now);
  if (!isString(message.task_id)) return [];
  const taskId = message.task_id;
  if (message.subtype === "task_started") {
    if (!isProcessTask(message)) return [];
    const start = processStart(state, message);
    if (message.is_backgrounded === false) {
      keepBounded(state.pending, taskId, start, PENDING_LIMIT);
      return [];
    }
    return changed(startProcess(state, taskId, start, now));
  }
  if (message.subtype === "task_updated") {
    const patch = isRecord(message.patch) ? message.patch : {};
    const pending = state.pending.get(taskId);
    if (patch.is_backgrounded === true && pending) {
      state.pending.delete(taskId);
      return changed(startProcess(state, taskId, pending, now));
    }
    const process = state.processes.get(taskId);
    const status = endedStatus(patch.status);
    if (!process || !status) return [];
    return endProcess(process, status, now, isString(patch.error) ? patch.error : null) ? [process] : [];
  }
  if (message.subtype !== "task_notification") return [];
  state.pending.delete(taskId);
  const process = state.processes.get(taskId);
  if (!process) return [];
  if (isString(message.output_file) && message.output_file)
    keepBounded(state.outputFiles, taskId, message.output_file, FINISHED_LIMIT);
  const summary = isString(message.summary) && message.summary ? message.summary : null;
  const ended = endProcess(process, endedStatus(message.status) ?? "completed", now, null);
  const summarized = summary !== null && summary !== process.summary;
  if (summarized) {
    process.summary = summary;
    process.exitCode = exitCodeOf(summary);
  }
  return ended || summarized ? [process] : [];
}

function foldLiveTasks(state: BackgroundProcessState, tasks: unknown, now: string): BackgroundProcess[] {
  if (!Array.isArray(tasks)) return [];
  const live = new Set(tasks.flatMap((task) => (isRecord(task) && isString(task.task_id) ? [task.task_id] : [])));
  const updates: BackgroundProcess[] = [];
  for (const task of tasks) {
    if (!isRecord(task) || !isString(task.task_id) || !isProcessTask(task)) continue;
    if (state.processes.has(task.task_id)) continue;
    const start = state.pending.get(task.task_id) ?? processStart(state, task);
    state.pending.delete(task.task_id);
    const process = startProcess(state, task.task_id, start, now);
    if (process) updates.push(process);
  }
  for (const [id, process] of state.processes)
    if (!live.has(id) && endProcess(process, "stopped", now, null)) updates.push(process);
  return updates;
}

function startProcess(
  state: BackgroundProcessState,
  taskId: string,
  start: ProcessStart,
  now: string,
): BackgroundProcess | null {
  const known = state.processes.get(taskId);
  if (known?.status === "running") {
    const command = known.command ?? start.command;
    const title = known.title || start.title;
    if (command === known.command && title === known.title) return null;
    known.command = command;
    known.title = title;
    return known;
  }
  const process: BackgroundProcess = {
    id: taskId,
    kind: start.kind || known?.kind || "",
    title: start.title || known?.title || "",
    command: start.command ?? known?.command ?? null,
    status: "running",
    startedAt: now,
    endedAt: null,
    exitCode: null,
    summary: null,
    output: null,
  };
  state.processes.delete(taskId);
  state.processes.set(taskId, process);
  state.outputFiles.delete(taskId);
  pruneFinished(state);
  return process;
}

function endProcess(
  process: BackgroundProcess,
  status: Exclude<AgentBackgroundProcessStatus, "running">,
  now: string,
  summary: string | null,
): boolean {
  if (process.status !== "running") return false;
  process.status = status;
  process.endedAt = now;
  if (summary) {
    process.summary = summary;
    process.exitCode = exitCodeOf(summary);
  }
  return true;
}

export function stopClaudeProcesses(state: BackgroundProcessState, now: string): BackgroundProcess[] {
  state.pending.clear();
  return [...state.processes.values()].filter((process) => endProcess(process, "stopped", now, null));
}

export function setProcessOutput(
  state: BackgroundProcessState,
  taskId: string,
  endedAt: string | null,
  output: string,
): BackgroundProcess | null {
  const process = state.processes.get(taskId);
  if (!process || process.endedAt !== endedAt || !output.trim()) return null;
  process.output = output;
  return process;
}

export function takeProcessOutputFile(state: BackgroundProcessState, taskId: string): string | null {
  const path = state.outputFiles.get(taskId);
  state.outputFiles.delete(taskId);
  return path && isAbsolute(path) && path.endsWith(OUTPUT_FILE_SUFFIX) ? path : null;
}

export const readProcessOutputTail = Effect.fn("BackgroundProcesses.readOutputTail")(function* (path: string) {
  return yield* Effect.tryPromise(() => readFileTail(path, OUTPUT_TAIL_BYTES)).pipe(Effect.orElseSucceed(() => ""));
});

async function readFileTail(path: string, bytes: number): Promise<string> {
  const file = await open(path, "r");
  try {
    const { size } = await file.stat();
    const length = Math.min(size, bytes);
    const buffer = Buffer.alloc(length);
    await file.read(buffer, 0, length, size - length);
    return buffer.toString("utf8").replace(/^\uFFFD+/u, "");
  } finally {
    await file.close();
  }
}

export function processForNotification(process: BackgroundProcess): BackgroundProcess {
  return clampAgentBackgroundProcess({
    ...process,
    title: redactText(process.title),
    command: process.command === null ? null : redactText(process.command),
    summary: process.summary === null ? null : redactText(process.summary),
    output: process.output === null ? null : redactText(process.output),
  });
}

function endedStatus(value: unknown): Exclude<AgentBackgroundProcessStatus, "running"> | null {
  if (value === "completed" || value === "failed" || value === "stopped") return value;
  if (value === "killed") return "stopped";
  return null;
}

function exitCodeOf(summary: string): number | null {
  const code = EXIT_CODE.exec(summary)?.[1];
  return code === undefined ? null : Number(code);
}

function pruneFinished(state: BackgroundProcessState): void {
  let finished = [...state.processes.values()].filter((process) => process.status !== "running").length;
  for (const [id, process] of state.processes) {
    if (finished <= FINISHED_LIMIT) break;
    if (process.status === "running") continue;
    state.processes.delete(id);
    state.outputFiles.delete(id);
    finished -= 1;
  }
}

function changed(process: BackgroundProcess | null): BackgroundProcess[] {
  return process ? [process] : [];
}

function keepBounded<Value>(map: Map<string, Value>, key: string, value: Value, limit: number): void {
  map.delete(key);
  map.set(key, value);
  for (const oldest of map.keys()) {
    if (map.size <= limit) break;
    map.delete(oldest);
  }
}

export function backgroundProcessFromNotification(agentId: string, params: unknown): AgentBackgroundProcess | null {
  if (!isRecord(params) || !isRecord(params.process)) return null;
  const candidates = [{ ...params.process, agentId }];
  const [process] = isAgentBackgroundProcesses(candidates) ? candidates : [];
  return process ?? null;
}

export class AgentBackgroundProcesses {
  readonly #byAgent = new Map<string, AgentBackgroundProcess[]>();

  note(process: AgentBackgroundProcess): void {
    const current = this.#byAgent.get(process.agentId) ?? [];
    const next = [process, ...current.filter((candidate) => candidate.id !== process.id)];
    const room = Math.max(0, AGENT_BACKGROUND_PROCESS_AGENT_LIMIT - next.filter(isRunning).length);
    const finished = new Set(next.filter((candidate) => !isRunning(candidate)).slice(0, room));
    this.#byAgent.set(
      process.agentId,
      next.filter((candidate) => isRunning(candidate) || finished.has(candidate)),
    );
  }

  list(agentIds: ReadonlySet<string>): AgentBackgroundProcess[] {
    const processes: AgentBackgroundProcess[] = [];
    for (const [agentId, list] of this.#byAgent) if (agentIds.has(agentId)) processes.push(...list);
    return processes.slice(0, AGENT_BACKGROUND_PROCESS_LIMIT);
  }

  forget(agentId: string): void {
    this.#byAgent.delete(agentId);
  }
}

function isRunning(process: AgentBackgroundProcess): boolean {
  return process.status === "running";
}
