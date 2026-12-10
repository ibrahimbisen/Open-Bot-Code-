// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Thread-start recorder (RT-C3). Records tests/fixtures/thread-start.json from the REAL ThreadLifecycle
// (src/backend/agent/thread-lifecycle.ts): ensureThread, startProviderThread (#startParams, #startProviderThread),
// startRoutineThread, closeRoutineThread, addRoutineDigest, threadParams, resumeThread, the Codex MCP registration
// (readCodexMcpConfig), the developer instructions (#instructions), tool manifests, the Codex archive retries, the runtime
// refresh, idle release, the busy checks and the work-step files. Every call to a dependency is logged in order with its
// answer; Rust replays the file in tests/thread_start.rs.
//
// Conventions (as start-delivery.json): entries `{k, a, r?, e?}`; `e` is the failure of the call, the JSON text of the
// error (`{kind, message, providerName?, method?, code?, data?}`, `kind` = the error class). A client in an argument is
// `{"$client": id}`; a client in an answer is `{"$client": id, provider, turnContext, methods}` (`methods` = the optional
// members it has). Values whose JSON is long are stored once in `blobs` and written as `{"$blob": n}`.
//
// Ports that are not dependencies of the class (module functions that need the app or the machine):
// - `fs.readFile [path, "utf8"]`, `fs.writeFile [path, text, {mode}]`, `fs.mkdir [path, {recursive, mode}]`,
//   `fs.rm [path, {force}]`, `fs.readdir [path, {withFileTypes}]` (answers `[{name, isFile}]`), `fs.rename [from, to]`;
//   a failure has `code` (`ENOENT`). An in-memory file system answers them.
// - `workspace.*` (workspace-sandbox), `lockLevel.*`, `folderLock.*`, `toolCatalog.*`: the real functions with a
//   scenario project-context source (their own inner calls are not logged).
// - `homeSkills.*`, `workspaceInstructions.*`, `mcpShapes.usableMcpServers [configs, toolRuntimes, withEndpoint,
//   agentId]` (each resolved stdio server also has `environment` = `mcpLaunchEnvironment(server)`),
//   `handoffToolSteps.readCapturedSteps [client, threadId, null, 10000]` (the time limit of the caller): scenario answers.
// - `developer.context [agent]`: the app-state inputs of `developerInstructions` (platform, browserAllowed, project,
//   folders, excluded, lockLines, automationCommand, workspaceSkillPath); the real `developerInstructions` runs as is.
// - `options.<name>` for the option callbacks (always passed; production answers the TS default when it has none),
//   `toolRuntimes.catalogCommand [config]`, `caller.held [agentId]` (the `held` argument of releaseIdleSession).
// Run from the repo root:  bun crates/runtime/tools/record-thread-start.ts
import { mock } from "bun:test";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Cause, Effect, Result, Schema } from "effect";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });
const SRC = "../../../src/backend";

process.env.OBC_TEST_TOKEN = "tok-123";
delete process.env.OBC_MISSING;

// ---------------------------------------------------------------- log
const BLOB_MIN = 1500;
const blobs: any[] = [];
const blobIndex = new Map<string, number>();
function blobify(v: any): any {
  if (Array.isArray(v)) v = v.map(blobify);
  else if (v && typeof v === "object") v = Object.fromEntries(Object.entries(v).map(([k, x]) => [k, blobify(x)]));
  const text = JSON.stringify(v);
  if (text === undefined || text.length <= BLOB_MIN) return v;
  let at = blobIndex.get(text);
  if (at === undefined) {
    at = blobs.length;
    blobs.push(v);
    blobIndex.set(text, at);
  }
  return { $blob: at };
}
const CLIENT = Symbol("client");
const METHODS = ["releaseThread", "nameThread", "holdsBackgroundWork", "mcpToolsFixedAtStart", "archiveThread", "newestTurnId", "catalogAsMcpTools", "sessionMcpServerName", "readHistory"];
const clientJson = (c: any) => ({ $client: c.id, provider: c.provider, turnContext: c.turnContext === true, methods: METHODS.filter((m) => typeof c[m] === "function") });
function plain(v: any, answer: boolean): any {
  if (v === undefined || typeof v === "function") return null;
  if (v && v[CLIENT]) return answer ? clientJson(v) : { $client: v.id };
  if (v instanceof Map) return Object.fromEntries([...v].map(([k, x]) => [k, plain(x, answer)]));
  if (v instanceof Set) return [...v].map((x) => plain(x, answer));
  if (v instanceof Error) return { $error: v.message };
  if (Array.isArray(v)) return v.map((x) => plain(x, answer));
  if (v && typeof v === "object")
    return Object.fromEntries(Object.entries(v).filter(([, x]) => x !== undefined && typeof x !== "function").map(([k, x]) => [k, plain(x, answer)]));
  return v;
}
function errorText(error: any): string {
  const out: any = { kind: error?.constructor?.name ?? "Error", message: String(error?.message ?? error) };
  for (const key of ["providerName", "method", "code", "data"]) if (error?.[key] !== undefined) out[key] = plain(error[key], true);
  return JSON.stringify(out);
}
let log: any[] = [];
const record = (k: string, args: any[], r?: any, e?: any) => {
  const entry: any = { k, a: blobify(args.map((a) => plain(a, false))) };
  if (e !== undefined) entry.e = errorText(e);
  else entry.r = blobify(plain(r, true));
  log.push(entry);
};

// ---------------------------------------------------------------- errors
const agentClient = await import(`${SRC}/agent-client`);
const { AppServerError } = await import(`${SRC}/app-server-client`);
const { CodexCliError } = await import(`${SRC}/cli`);
const { TimeoutError } = await import(`${SRC}/with-timeout`);
/** The private class of `acp-client.ts`: an `Error` subclass that no predicate names. */
class MissingAcpSessionError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "MissingAcpSessionError";
  }
}
function makeError(d: any): any {
  switch (d.kind) {
    case "AppServerError":
      return new AppServerError(d.message, d.code, d.data);
    case "RequestTimeoutError":
      return new agentClient.RequestTimeoutError(d.providerName, d.method);
    case "ProviderStoppedError":
      return new agentClient.ProviderStoppedError(d.providerName, d.message);
    case "MissingClaudeSessionError":
      return new agentClient.MissingClaudeSessionError(d.thread);
    case "CodexCliError":
      return new CodexCliError(d.message, d.code);
    case "TimeoutError":
      return new TimeoutError(d.message);
    case "FsError":
      return Object.assign(new Error(d.message), { code: d.code });
    case "MissingAcpSessionError":
      return new MissingAcpSessionError(d.message);
    case "String":
      return new String(d.message);
    default:
      return new Error(d.message);
  }
}
/** The failure of a faked dependency: a tagged error with `cause`, as the real dependencies fail. */
class DepFailed extends Schema.TaggedError<DepFailed>()("DepFailed", { cause: Schema.Defect() }) {}
const depFailed = (cause: unknown) => new DepFailed({ cause });
const WRAPPERS = ["ThreadOperationFailed", "McpShapeFailed", "ProviderClientOperationError", "HomeSkillReadFailed", "DepFailed"];
function unwrap(x: any): any {
  while (x && typeof x === "object" && "cause" in x && (x instanceof DepFailed || WRAPPERS.includes(x._tag))) x = x.cause;
  return x;
}

// ---------------------------------------------------------------- answers
interface Scenario {
  name: string;
  agents: any[];
  clients: any[];
  ops: any[];
  answers?: Record<string, any>;
  options?: Record<string, any>;
  config?: Record<string, boolean>;
  defaults?: any;
  projects?: Record<string, any>;
  channelFolders?: Record<string, string[]>;
  sessions?: any[];
  conv?: any;
  files?: Record<string, string>;
  dirs?: string[];
  fsFail?: Array<{ op: string; match: string; code: string; times?: number }>;
  history?: any[];
  reset?: string | null;
  subagents?: Record<string, any[]>;
  memories?: any[];
  stored?: number;
  starting?: Record<string, any[]>;
  heldThreads?: Record<string, string[]>;
  blockedDrain?: string[];
  activeTurns?: Record<string, string>;
  skillFolders?: Record<string, string[]>;
  userSkillFolders?: Record<string, string[]>;
  homeSkills?: any[];
  instructionsFiles?: Record<string, any>;
  missingInstructionFiles?: Record<string, string[]>;
  missingCommands?: string[];
  endpoints?: Record<string, any>;
  catalog?: Record<string, any>;
  captured?: Record<string, Record<string, string>>;
  held?: string[];
  requests?: Record<string, any>;
  owners?: Record<string, string>;
  prepare?: (lifecycle: any) => void;
}
let S: Scenario;
const counters = new Map<string, number>();
const keyPart = (a: any) => (a && typeof a === "object" ? (a[CLIENT] ? a.id : (a.id ?? JSON.stringify(plain(a, false)))) : String(a));
const NONE = Symbol("none");
function answerOf(name: string, args: any[]): any {
  const parts = args.map(keyPart);
  for (let n = parts.length; n >= 0; n--) {
    const key = [name, ...parts.slice(0, n)].join("|");
    if (!S.answers || !(key in S.answers)) continue;
    let value = S.answers[key];
    if (value && typeof value === "object" && Array.isArray(value.$seq)) {
      const at = counters.get(key) ?? 0;
      counters.set(key, at + 1);
      value = value.$seq[Math.min(at, value.$seq.length - 1)];
    }
    if (value && typeof value === "object" && value.$default) return NONE;
    return value;
  }
  return NONE;
}
const failsWith = (v: any) => v && typeof v === "object" && !Array.isArray(v) && "$fail" in v;

let depth = 0;
/** A synchronous dependency or module function: logged with its answer; a `$fail` answer throws. */
function syncPort(name: string, args: any[], compute: () => any, shown?: (v: any) => any): any {
  if (depth > 0 || S === undefined) return compute();
  let ret = answerOf(name, args);
  if (ret === NONE) {
    depth++;
    try {
      ret = compute();
    } catch (error) {
      depth--;
      record(name, args, undefined, error);
      throw error;
    }
    depth--;
  } else if (failsWith(ret)) {
    const error = makeError(ret.$fail);
    record(name, args, undefined, error);
    throw error;
  }
  record(name, args, shown ? shown(ret) : ret);
  return ret;
}
/** A dependency that answers an Effect: logged when it is called; a `$fail` answer is a failure with `.cause`. */
function effectPort(name: string, args: any[], compute: () => any, shown?: (v: any) => any): Effect.Effect<any, any> {
  if (depth > 0 || S === undefined) {
    const v = compute();
    return Effect.isEffect(v) ? v : Effect.succeed(v);
  }
  const ret = answerOf(name, args);
  if (ret !== NONE) {
    if (failsWith(ret)) {
      const error = makeError(ret.$fail);
      record(name, args, undefined, error);
      return Effect.fail(depFailed(error));
    }
    record(name, args, shown ? shown(ret) : ret);
    return Effect.succeed(ret);
  }
  let v: any;
  depth++;
  try {
    v = compute();
  } catch (error) {
    depth--;
    record(name, args, undefined, error);
    return Effect.fail(depFailed(error));
  }
  if (!Effect.isEffect(v)) {
    depth--;
    record(name, args, shown ? shown(v) : v);
    return Effect.succeed(v);
  }
  // a real Effect: it runs when the caller yields it, still inside the guard
  return (v as Effect.Effect<any, any>).pipe(
    Effect.exit,
    Effect.flatMap((exit: any) => {
      depth--;
      if (exit._tag === "Success") {
        record(name, args, shown ? shown(exit.value) : exit.value);
        return Effect.succeed(exit.value);
      }
      const failure = unwrap(Cause.squash(exit.cause));
      record(name, args, undefined, failure);
      return Effect.fail(depFailed(failure));
    }),
  );
}

// ---------------------------------------------------------------- in-memory file system
let files = new Map<string, string>();
let dirs = new Set<string>();
const parentOf = (p: string) => p.slice(0, p.lastIndexOf("/")) || "/";
const fsError = (code: string, message: string) => Object.assign(new Error(message), { code });
const fsFailures = new Map<number, number>();
function fsFailure(op: string, path: string): any {
  for (const [index, rule] of (S.fsFail ?? []).entries()) {
    if (rule.op !== op || !path.includes(rule.match)) continue;
    const used = fsFailures.get(index) ?? 0;
    if (rule.times !== undefined && used >= rule.times) continue;
    fsFailures.set(index, used + 1);
    const words: Record<string, string> = { EACCES: "permission denied", EISDIR: "illegal operation on a directory", ENOSPC: "no space left on device" };
    return fsError(rule.code, `${rule.code}: ${words[rule.code] ?? "failed"}, ${op === "readdir" ? "scandir" : op === "writeFile" || op === "readFile" ? "open" : op} '${path}'`);
  }
  return null;
}
function fsPort(name: string, args: any[], compute: () => any, shown?: (v: any) => any): Promise<any> {
  if (depth > 0 || S === undefined) return Promise.resolve().then(compute);
  const op = name.slice(3);
  const failure = fsFailure(op, String(args[0]));
  if (failure) {
    record(name, args, undefined, failure);
    return Promise.reject(failure);
  }
  try {
    const ret = compute();
    record(name, args, shown ? shown(ret) : ret);
    return Promise.resolve(ret);
  } catch (error) {
    record(name, args, undefined, error);
    return Promise.reject(error);
  }
}
const fsReal = await import("node:fs/promises");
mock.module("node:fs/promises", () => ({
  ...fsReal,
  readFile: (path: string, encoding: any) =>
    fsPort("fs.readFile", [path, encoding], () => {
      if (dirs.has(path)) throw fsError("EISDIR", "EISDIR: illegal operation on a directory, read");
      if (!files.has(path)) throw fsError("ENOENT", `ENOENT: no such file or directory, open '${path}'`);
      return files.get(path);
    }),
  writeFile: (path: string, text: string, options: any) =>
    fsPort("fs.writeFile", [path, text, options], () => {
      if (!dirs.has(parentOf(path))) throw fsError("ENOENT", `ENOENT: no such file or directory, open '${path}'`);
      files.set(path, String(text));
      return undefined;
    }),
  mkdir: (path: string, options: any) =>
    fsPort("fs.mkdir", [path, options], () => {
      const missing: string[] = [];
      for (let p = path; !dirs.has(p) && p !== "/"; p = parentOf(p)) missing.unshift(p);
      for (const p of missing) dirs.add(p);
      return missing.length > 0 ? missing[0] : undefined;
    }),
  rm: (path: string, options: any) =>
    fsPort("fs.rm", [path, options], () => {
      files.delete(path);
      return undefined;
    }),
  readdir: (path: string, options: any) =>
    fsPort(
      "fs.readdir",
      [path, options],
      () => {
        if (!dirs.has(path)) throw fsError("ENOENT", `ENOENT: no such file or directory, scandir '${path}'`);
        const names = new Map<string, boolean>();
        for (const f of files.keys()) if (parentOf(f) === path) names.set(f.slice(path.length + 1), true);
        for (const d of dirs) if (parentOf(d) === path && d !== path) names.set(d.slice(path.length + 1), false);
        return [...names].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([name, file]) => ({ name, isFile: () => file, isDirectory: () => !file }));
      },
      (entries) => entries.map((e: any) => ({ name: e.name, isFile: e.isFile() })),
    ),
  rename: (from: string, to: string) =>
    fsPort("fs.rename", [from, to], () => {
      if (!files.has(from)) throw fsError("ENOENT", `ENOENT: no such file or directory, rename '${from}' -> '${to}'`);
      files.set(to, files.get(from) as string);
      files.delete(from);
      return undefined;
    }),
}));

// ---------------------------------------------------------------- module ports
const projectContext = await import(`${SRC}/projects/project-context`);
const projectPrompt = await import(`${SRC}/projects/project-prompt`);
const { automationRunCommand } = await import(`${SRC}/automation-command`);
const { browserAllowed } = await import(`${SRC}/agent/browser-gate`);
const { isReservedMcpServerName } = await import("@codebot/contracts/ipc");
const { sourceText } = await import("@codebot/i18n/source");

const sandbox = await import(`${SRC}/agent/workspace-sandbox`);
const sandboxReal = { ...sandbox };
const lockLevel = await import(`${SRC}/lock/lock-level`);
const lockLevelReal = { ...lockLevel };
const folderLock = await import(`${SRC}/lock/folder-lock`);
const folderLockReal = { ...folderLock };
const lockPrompt = await import(`${SRC}/lock/lock-prompt`);
const catalog = await import(`${SRC}/agent/tool-catalog`);
const catalogReal = { ...catalog };
const shapes = await import(`${SRC}/mcp-provider-shapes`);
const shapesReal = { ...shapes };
const homeSkills = await import(`${SRC}/home-skills`);
const instructions = await import(`${SRC}/agent/workspace-instructions`);
const toolSteps = await import(`${SRC}/agent/handoff-tool-steps`);
const developer = await import(`${SRC}/agent/developer-instructions`);
const developerReal = developer.developerInstructions;
const replyRule = await import(`${SRC}/agent/reply-rule`);
const replyRuleReal = replyRule.agentReplyRule;

sandboxReal.setChannelFolderSource((agentId: string) => S.channelFolders?.[agentId] ?? []);
projectContext.setAgentProjectContextSource((agentId: string) => S.projects?.[agentId] ?? null);

mock.module(`${SRC}/agent/workspace-sandbox`, () => ({
  ...sandboxReal,
  checkAgentFolders: (agent: any) => effectPort("workspace.checkAgentFolders", [agent], () => sandboxReal.checkAgentFolders(agent)),
  existingAgentFolders: (agent: any) => syncPort("workspace.existingAgentFolders", [agent], () => sandboxReal.existingAgentFolders(agent)),
  workspaceWritableRoots: (agent: any, root: string) => syncPort("workspace.workspaceWritableRoots", [agent, root], () => sandboxReal.workspaceWritableRoots(agent, root)),
  workspaceExcludedFolders: (agent: any) => syncPort("workspace.workspaceExcludedFolders", [agent], () => sandboxReal.workspaceExcludedFolders(agent)),
  agentWorkingDirectory: (agent: any) => syncPort("workspace.agentWorkingDirectory", [agent], () => sandboxReal.agentWorkingDirectory(agent)),
  codexApprovalPolicy: (agent: any, asksFirst: boolean) => syncPort("workspace.codexApprovalPolicy", [agent, asksFirst], () => sandboxReal.codexApprovalPolicy(agent, asksFirst)),
  codexSandboxMode: (agent: any) => syncPort("workspace.codexSandboxMode", [agent], () => sandboxReal.codexSandboxMode(agent)),
  codexSandboxConfig: (agent: any, root: string) => syncPort("workspace.codexSandboxConfig", [agent, root], () => sandboxReal.codexSandboxConfig(agent, root)),
}));
mock.module(`${SRC}/lock/lock-level`, () => ({
  ...lockLevelReal,
  agentLockLevel: (agent: any) => syncPort("lockLevel.agentLockLevel", [agent], () => lockLevelReal.agentLockLevel(agent)),
  lockEnforced: (agent: any) => syncPort("lockLevel.lockEnforced", [agent], () => lockLevelReal.lockEnforced(agent)),
}));
mock.module(`${SRC}/lock/folder-lock`, () => ({
  ...folderLockReal,
  agentFolderLock: (agent: any, root: string) => syncPort("folderLock.agentFolderLock", [agent, root], () => folderLockReal.agentFolderLock(agent, root)),
  folderLockParam: (agent: any, root: string) => syncPort("folderLock.folderLockParam", [agent, root], () => folderLockReal.folderLockParam(agent, root)),
}));
mock.module(`${SRC}/agent/tool-catalog`, () => ({
  ...catalogReal,
  visibleDynamicTools: (provider: string) => syncPort("toolCatalog.visibleDynamicTools", [provider], () => catalogReal.visibleDynamicTools(provider)),
  toolCatalogNames: (provider: string) => syncPort("toolCatalog.toolCatalogNames", [provider], () => catalogReal.toolCatalogNames(provider)),
}));
const shownRuntimes = (tools: any) => ({ binDirectories: tools.binDirectories, commandAliases: tools.commandAliases, ...(tools.catalogCommand ? { catalogCommand: true } : {}) });
function fakeUsable(configs: any[], tools: any, withEndpoint: boolean): any[] {
  return configs
    .filter((config) => config.enabled && !isReservedMcpServerName(config.name))
    .map((config) => {
      if (config.transport !== "stdio") {
        const resolved = withEndpoint ? (S.endpoints?.[config.name] ?? { url: config.url, authorization: null, proxied: false }) : { url: config.url, authorization: null, proxied: false };
        if ("error" in resolved) return { config, error: resolved.error, reason: "unusable" };
        return { config, command: "", args: [], workingDirectory: "", path: null, ...resolved };
      }
      const path = "/usr/local/bin:/usr/bin:/bin";
      const catalog = tools.catalogCommand?.(config) ?? null;
      let server: any;
      if (catalog !== null && catalog !== "pending") {
        server = { config, command: catalog.command, args: [...catalog.args, ...config.args], workingDirectory: config.workingDirectory.trim(), path, url: "", authorization: null, proxied: false };
      } else if (S.missingCommands?.includes(config.command)) {
        return { config, error: sourceText("error.backend.mcpCommandNotFound", { command: config.command }), reason: "command_not_found" };
      } else {
        const command = config.command.startsWith("/") ? config.command : `/usr/local/bin/${config.command.trim()}`;
        server = { config, command, args: [...config.args], workingDirectory: config.workingDirectory.trim(), path, url: "", authorization: null, proxied: false };
      }
      return { ...server, environment: shapesReal.mcpLaunchEnvironment(server) };
    });
}
mock.module(`${SRC}/mcp-provider-shapes`, () => ({
  ...shapesReal,
  usableMcpServers: (configs: any[], tools: any = shapesReal.NO_MCP_TOOL_RUNTIMES, endpoint?: any, agentId: string | null = null) =>
    effectPort("mcpShapes.usableMcpServers", [configs, shownRuntimes(tools), endpoint !== undefined, agentId], () => fakeUsable(configs, tools, endpoint !== undefined)),
}));
mock.module(`${SRC}/home-skills`, () => ({
  ...homeSkills,
  skillFolderNames: (dir: string) => effectPort("homeSkills.skillFolderNames", [dir], () => new Set(S.skillFolders?.[dir] ?? [])),
  userSkillFolderNames: (dir: string) => effectPort("homeSkills.userSkillFolderNames", [dir], () => S.userSkillFolders?.[dir] ?? []),
  listHomeSkills: () => effectPort("homeSkills.listHomeSkills", [], () => S.homeSkills ?? []),
}));
mock.module(`${SRC}/agent/workspace-instructions`, () => ({
  ...instructions,
  promptInstructionsFile: (workspace: string, cliReads: readonly string[]) =>
    effectPort("workspaceInstructions.promptInstructionsFile", [workspace, cliReads], () => {
      const file = S.instructionsFiles?.[workspace];
      if (!file) return null;
      return { fileName: file.fileName, text: file.text, truncated: file.truncated ?? false, readByCli: file.readByCli ?? cliReads.includes(file.fileName) };
    }),
  missingInstructionFileNames: (workspace: string) => effectPort("workspaceInstructions.missingInstructionFileNames", [workspace], () => S.missingInstructionFiles?.[workspace] ?? []),
}));
mock.module(`${SRC}/agent/handoff-tool-steps`, () => ({
  ...toolSteps,
  readCapturedSteps: (client: any, threadId: string, turnId?: string) =>
    effectPort("handoffToolSteps.readCapturedSteps", [client, threadId, turnId ?? null, 10000], () => new Map(Object.entries(S.captured?.[threadId] ?? {}))),
}));
function developerContext(agent: any, automationRoot: string) {
  const project = projectContext.agentProjectContext(agent.id);
  const folders = sandboxReal.existingAgentFolders(agent).filter((folder: string) => folder !== project?.mainFolder);
  return {
    platform: process.platform,
    browserAllowed: browserAllowed(),
    project: project ? { workingDirectoryText: projectPrompt.projectWorkingDirectoryText(project, agent.workspacePath), instructionLines: projectPrompt.projectInstructionLines(project) } : null,
    folders,
    excluded: sandboxReal.workspaceExcludedFolders(agent),
    lockLines: lockPrompt.lockInstructions(agent, folders),
    automationCommand: automationRunCommand({ root: automationRoot, agentId: agent.id, routineId: "<routineId>", payload: "<what happened>", waitId: "<waitId>", platform: process.platform }),
    workspaceSkillPath: join(agent.workspacePath, ".agents", "skills", "<name>", "SKILL.md"),
  };
}
mock.module(`${SRC}/agent/developer-instructions`, () => ({
  ...developer,
  developerInstructions: (agent: any, sharedRoot: string, memories: any[], automationRoot: string, defaults: any, options: any) => {
    if (depth === 0) syncPort("developer.context", [agent], () => developerContext(agent, automationRoot));
    depth++;
    try {
      return developerReal(agent, sharedRoot, memories, automationRoot, defaults, options);
    } finally {
      depth--;
    }
  },
}));

const { ThreadLifecycle } = await import(`${SRC}/agent/thread-lifecycle`);
const { decodeRecordResponse, decodeTurnResponse } = await import(`${SRC}/protocol`);
const CODEX_DIRECT_ONLY_NAMESPACES = [...catalogReal.visibleDynamicTools("codex").map((namespace: any) => namespace.name), "image_gen"];

// ---------------------------------------------------------------- model of the app state
const NOW = "2026-03-01T10:00:00.000Z";
interface Model {
  agents: any[];
  sessions: any[];
  sessionAgent: Map<string, string>;
  nextSession: number;
  publicThreads: Map<string, string>;
  threadToAgent: Map<string, string>;
  loaded: Map<string, any>;
  unloaded: Map<string, any>;
  routine: Map<string, string>;
  tasks: Set<string>;
  channels: Map<string, string>;
  executions: Set<string>;
  snapshots: Array<[string, { threadId: string; activeTurnId: string | null }]>;
  clients: Map<string, any>;
  nextThread: number;
}
let M: Model;
const agentOf = (id: string) => M.agents.find((a) => a.id === id);
function bindSession(threadId: string, provider: string, externalSessionId: string, model: string, effort: string, agentId: string) {
  for (const s of M.sessions) if (s.threadId === threadId && s.provider === provider && s.state === "active") s.state = "inactive";
  const id = `ps-${++M.nextSession}`;
  M.sessions.push({ id, threadId, provider, externalSessionId, model, effort, state: "active", createdAt: NOW, updatedAt: NOW, resumeCursor: null });
  M.sessionAgent.set(id, agentId);
}
function historyPage(agentId: string, threadId: string, sel: any) {
  let list = [...(S.history ?? [])].reverse();
  if (sel.acrossResets) return { messages: S.reset ? [list[0]].filter(Boolean) : [], resetMessageId: S.reset ?? null };
  if (sel.author) list = list.filter((r) => r.message.author === sel.author);
  if (sel.before) {
    const at = list.findIndex((r) => r.message.id === sel.before);
    list = at < 0 ? [] : list.slice(at + 1);
  }
  return { messages: list.slice(0, sel.limit), resetMessageId: S.reset ?? null };
}
const publicOf = (agentId: string, ext: string) => M.publicThreads.get(ext) ?? (M.executions.has(ext) ? ext : (agentOf(agentId)?.threadId ?? ext));

const SYNC: Record<string, (a: any[]) => any> = {
  "store.list": () => M.agents,
  "store.get": (a) => agentOf(a[0]) ?? null,
  "store.agentDefaults": () => S.defaults ?? { allowAutomation: false, allowNewChat: false, quickAcknowledgement: false, planStartAfterMs: 30000, automationRunsPerHour: 20, commitCoAuthor: true },
  "store.bindProviderSession": (a) => {
    const agent = agentOf(a[0]);
    bindSession(agent.threadId, a[1], a[2], agent.model, agent.reasoningEffort, a[0]);
  },
  "store.clearSessionSettingReset": (a) => {
    const agent = agentOf(a[0]);
    agent.sessionSettingResets = (agent.sessionSettingResets ?? []).filter((x: string) => x !== a[1]);
  },
  "store.database.activeProviderSession": (a) => [...M.sessions].reverse().find((s) => s.threadId === a[0] && s.provider === a[1] && s.state === "active") ?? null,
  "store.database.listProviderSessions": (a) => M.sessions.filter((s) => s.threadId === a[0]),
  "store.database.bindProviderSession": (a) => {
    const owner = [...M.threadToAgent].find(([ext]) => ext === a[0].externalSessionId)?.[1] ?? M.agents.find((x) => x.threadId === a[0].threadId)?.id ?? "";
    bindSession(a[0].threadId, a[0].provider, a[0].externalSessionId, a[0].model, a[0].effort, owner);
  },
  "store.database.deactivateProviderSessions": (a) => {
    for (const s of M.sessions) if (s.threadId === a[0] && s.state === "active") s.state = "inactive";
  },
  "store.database.listProviderSessionIds": (a) => M.sessions.filter((s) => a.length === 0 || s.externalSessionId === a[0]).map((s) => s.id),
  "store.database.listExternalSessionIds": () => [...new Set(M.sessions.map((s) => s.externalSessionId))],
  "store.database.activeProviderSessionThreads": (a) => [...new Set(M.sessions.filter((s) => s.state === "active" && M.sessionAgent.get(s.id) === a[0]).map((s) => s.threadId))],
  "store.database.readActiveTurnId": (a) => S.activeTurns?.[`${a[0]}|${a[1]}`] ?? null,
  "store.database.readConversationMessagesOfItemType": (a) => S.subagents?.[a[1]] ?? [],
  "store.database.readAgentHistory": (a) => historyPage(a[0], a[1], a[2]),
  "conversation.registerExecutionThread": (a) => {
    M.executions.add(a[1]);
  },
  "conversation.bindThread": (a) => {
    if (a[2]) M.publicThreads.set(a[0], a[2]);
    M.threadToAgent.set(a[0], a[1]);
  },
  "conversation.unbindThread": (a) => {
    M.threadToAgent.delete(a[0]);
    M.publicThreads.delete(a[0]);
  },
  // undefined, not null, when there is none: as ConversationRuntime (a default parameter takes undefined only)
  "conversation.loadedClientFor": (a) => M.loaded.get(a[0]),
  "conversation.openClientFor": (a) => M.loaded.get(a[0]) ?? M.unloaded.get(a[0]),
  "conversation.markThreadLoaded": (a) => {
    M.loaded.set(a[0], a[1]);
    M.unloaded.delete(a[0]);
  },
  "conversation.unloadThread": (a) => {
    M.loaded.delete(a[0]);
    M.unloaded.delete(a[0]);
  },
  "conversation.openAgentThreads": (a) =>
    [...M.threadToAgent].filter(([, owner]) => owner === a[0]).flatMap(([ext]) => {
      const client = M.loaded.get(ext) ?? M.unloaded.get(ext);
      return client ? [[ext, client]] : [];
    }),
  "conversation.ensureSnapshot": (a) => ({ agentId: a[0], threadId: a[1], activeTurnId: null, revision: 1, messages: [] }),
  "conversation.publicThreadId": (a) => publicOf(a[0], a[1]),
  "conversation.isSideThread": (a) => M.tasks.has(a[0]) || M.channels.has(a[0]),
  "conversation.isTaskThread": (a) => M.tasks.has(a[0]),
  "conversation.isExecutionThread": (a) => M.executions.has(a[0]),
  "conversation.channelForThread": (a) => M.channels.get(a[0]) ?? null,
  "conversation.agentForThread": (a) => M.threadToAgent.get(a[0]),
  "conversation.isRoutineSession": (a) => M.routine.has(a[0]),
  "conversation.registerRoutineSession": (a) => {
    M.routine.set(a[1], a[0]);
  },
  "conversation.forgetRoutineSession": (a) => {
    M.routine.delete(a[0]);
  },
  "conversation.activeSnapshots": () => M.snapshots,
  "memories.essentialFor": () => S.memories ?? [],
  "memories.limit": () => 200,
  "memories.listFor": () => (S.memories ?? []).concat(Array.from({ length: S.stored ?? 0 }, (_, i) => ({ id: `stored-${i}` }))),
  "compaction.mayDrain": (a) => !S.blockedDrain?.includes(a[0]),
  "compaction.heldThreads": (a) => S.heldThreads?.[a[0]] ?? [],
  "mailbox.startingDeliveriesForAgent": (a) => S.starting?.[a[0]] ?? [],
  "hooks.logRecovery": () => undefined,
  "hooks.logReleaseFailure": () => undefined,
  "hooks.reportMcpDrops": () => undefined,
  "hooks.logHandoffReadFailure": () => undefined,
  "caller.held": (a) => !!S.held?.includes(a[0]),
};
const EFFECTS: Record<string, (a: any[]) => any> = {
  "store.ensureThreadId": (a) => {
    const agent = agentOf(a[0]);
    if (!agent.threadId) agent.threadId = `pub-${a[0]}`;
    return agent.threadId;
  },
  "compaction.forgetThread": () => undefined,
};
const dep = (prefix: string, props: Record<string, any> = {}): any =>
  new Proxy({} as any, {
    get(_t, p: any) {
      if (typeof p !== "string" || p === "then") return undefined;
      if (p in props) return props[p];
      const name = `${prefix}.${p}`;
      if (name in EFFECTS) return (...args: any[]) => effectPort(name, args, () => EFFECTS[name](args));
      if (!(name in SYNC)) throw new Error(`unmodeled ${name}`);
      return (...args: any[]) => syncPort(name, args, () => SYNC[name](args));
    },
  });

// ---------------------------------------------------------------- clients
function codexConfig(own: Record<string, any> = {}, extra: any = {}) {
  return {
    config: { mcp_servers: own, ...(extra.config ?? {}) },
    layers: [
      { name: { type: "system", file: "/etc/codex/config.toml" }, version: "sys-1", config: {} },
      ...(extra.noUserLayer ? [] : [{ name: { type: "user", file: "/home/u/.codex/config.toml", ...(extra.profile ? { profile: extra.profile } : {}) }, ...(extra.noVersion ? {} : { version: extra.version ?? "v1" }), config: { mcp_servers: extra.saved ?? own } }]),
    ],
  };
}
function defaultRequest(client: any, method: string, params: any): any {
  if (method === "thread/start") return { thread: { id: `ext-${client.provider}-${++M.nextThread}` } };
  if (method === "thread/resume") return { thread: { id: params.threadId, name: null } };
  if (method === "config/read") return codexConfig();
  if (method === "turn/start") return { turn: { id: "turn-1", status: "inProgress" } };
  return {};
}
function makeClient(def: any): any {
  const client: any = { [CLIENT]: true, id: def.id, provider: def.provider };
  if (def.turnContext !== undefined) client.turnContext = def.turnContext;
  Object.defineProperty(client, "running", { get: () => syncPort("client.running", [client], () => def.running ?? true), enumerable: false });
  client.request = (method: string, params: any, decoder: (v: unknown) => any) => {
    if (depth > 0) throw new Error("client.request under a guard");
    const raw = answerOf("client.request", [client, method, params]);
    if (raw !== NONE && failsWith(raw)) {
      const error = makeError(raw.$fail);
      record("client.request", [client, method, params], undefined, error);
      return Effect.fail(depFailed(error));
    }
    const value = raw === NONE ? defaultRequest(client, method, params) : raw;
    record("client.request", [client, method, params], value);
    try {
      return Effect.succeed(decoder(value));
    } catch (error) {
      return Effect.fail(depFailed(error));
    }
  };
  const methods = def.methods ?? [];
  const effectMethod = (name: string, dflt: (args: any[]) => any) => (...args: any[]) => effectPort(`client.${name}`, [client, ...args], () => dflt(args));
  if (methods.includes("releaseThread")) client.releaseThread = effectMethod("releaseThread", () => undefined);
  if (methods.includes("nameThread")) client.nameThread = effectMethod("nameThread", () => undefined);
  if (methods.includes("holdsBackgroundWork")) client.holdsBackgroundWork = effectMethod("holdsBackgroundWork", () => false);
  if (methods.includes("archiveThread")) client.archiveThread = effectMethod("archiveThread", () => undefined);
  if (methods.includes("newestTurnId")) client.newestTurnId = effectMethod("newestTurnId", () => null);
  if (methods.includes("readHistory")) client.readHistory = () => Effect.die("the recorder fakes readCapturedSteps");
  if (methods.includes("mcpToolsFixedAtStart")) client.mcpToolsFixedAtStart = (ext: string) => syncPort("client.mcpToolsFixedAtStart", [client, ext], () => true);
  if (methods.includes("catalogAsMcpTools")) client.catalogAsMcpTools = (model: string) => syncPort("client.catalogAsMcpTools", [client, model], () => false);
  if (methods.includes("sessionMcpServerName")) client.sessionMcpServerName = (config: any, cwd: string) => syncPort("client.sessionMcpServerName", [client, config, cwd], () => `editor_${config.name}`);
  return client;
}

// ---------------------------------------------------------------- the lifecycle under test
const option = (name: string, args: any[], dflt: () => any) =>
  syncPort(`options.${name}`, args, () => {
    const v = S.options?.[name];
    if (typeof v === "function") return v(...args);
    return v !== undefined ? v : dflt();
  });
function runtimes(): any {
  const value = S.options?.mcpToolRuntimes ?? shapesReal.NO_MCP_TOOL_RUNTIMES;
  const tools: any = { binDirectories: value.binDirectories, commandAliases: value.commandAliases };
  if (S.catalog) tools.catalogCommand = (config: any) => syncPort("toolRuntimes.catalogCommand", [config], () => S.catalog?.[config.name] ?? null);
  return syncPort("options.mcpToolRuntimes", [], () => tools, shownRuntimes);
}
function build(): any {
  const config = S.config ?? {};
  return new ThreadLifecycle({
    store: dep("store", { sharedRoot: "/codebot/Shared", automationRoot: "/codebot/automation", database: dep("store.database", { userDataPath: "/obc-user" }) }),
    mailbox: dep("mailbox"),
    conversation: dep("conversation"),
    memories: dep("memories"),
    compaction: dep("compaction"),
    hooks: dep("hooks"),
    mcpServers: (agentId: string) => option("mcpServers", [agentId], () => []),
    mcpToolRuntimes: runtimes,
    mcpEndpoint: () => Effect.die("the recorder fakes usableMcpServers"),
    mcpProxyFingerprint: (configs: any[]) => effectPort("options.mcpProxyFingerprint", [configs], () => S.options?.mcpProxyFingerprint ?? null),
    mcpProxiedServerIds: (configs: any[]) => option("mcpProxiedServerIds", [configs], () => []),
    agentEnvironment: () => option("agentEnvironment", [], () => ({})),
    passwordVaultConnected: () => option("passwordVaultConnected", [], () => false),
    vaultItems: (agentId: string) => option("vaultItems", [agentId], () => ({ available: false, cards: false, contacts: false })),
    serverHost: config.serverHost ?? false,
    agentCursorDrawn: config.agentCursorDrawn ?? false,
    computerUseOnWayland: config.computerUseOnWayland ?? false,
    computerUseInputRefused: () => option("computerUseInputRefused", [], () => false),
    computerUseForegroundInput: config.computerUseForegroundInput ?? false,
    responseStyle: () => option("responseStyle", [], () => "classic"),
    replyRule: (agentId: string) => option("replyRule", [agentId], () => replyRuleReal(agentId, null)),
    workingStyle: () => option("workingStyle", [], () => ""),
    personThread: (agentId: string, threadId: string) => option("personThread", [agentId, threadId], () => false),
    memoryReview: () => option("memoryReview", [], () => false),
    skillRevision: () => option("skillRevision", [], () => false),
    sectionTeammates: (agentId: string) => option("sectionTeammates", [agentId], () => null),
    channelThread: (threadId: string) => option("channelThread", [threadId], () => M.channels.has(threadId)),
    branchThread: (threadId: string) => option("branchThread", [threadId], () => false),
    importedHistory: (threadId: string) => option("importedHistory", [threadId], () => false),
    routineThread: (threadId: string) => option("routineThread", [threadId], () => false),
    asksFirst: (agentId: string) => option("asksFirst", [agentId], () => false),
  } as any);
}

// ---------------------------------------------------------------- scenario data
const { createHash } = await import("node:crypto");
const sha = (text: string) => createHash("sha256").update(text).digest("hex");
const P = {
  handoff: (ext: string) => `/obc-user/provider-handoffs/${sha(ext)}`,
  toolset: (ext: string) => `/obc-user/provider-toolsets/${sha(ext)}`,
  steps: (id: string) => `/obc-user/provider-work-steps/v2/${sha(id)}`,
  legacySteps: (ext: string) => `/obc-user/provider-work-steps/${sha(ext)}`,
  archives: "/obc-user/provider-archive-retries.json",
};
const BASE = { title: " Builder ", description: "Builds and fixes the web app. ", reasoningEffort: "medium", access: "workspace", additionalFolders: [], excludedFolders: [], sessionSettingResets: [] };
const A = {
  codex: { ...BASE, id: "a1", name: "Mia", provider: "codex", model: "gpt-5.2", threadId: "pub-a1", workspacePath: "/work/mia" },
  claude: { ...BASE, id: "a2", name: "Noah", provider: "claude", model: "claude-opus-4", threadId: "pub-a2", workspacePath: "/work/noah", reasoningEffort: "high" },
  grok: { ...BASE, id: "a3", name: "Gus", provider: "grok", model: "grok-4", threadId: "pub-a3", workspacePath: "/work/gus" },
  opencode: { ...BASE, id: "a4", name: "Olga", provider: "opencode", model: "openai/gpt-5", threadId: "pub-a4", workspacePath: "/work/olga", access: "full" },
  antigravity: { ...BASE, id: "a5", name: "Ana", provider: "antigravity", model: "gemini-3-pro", threadId: "pub-a5", workspacePath: "/work/ana" },
  acp: { ...BASE, id: "a6", name: "Ace", provider: "acp", model: "my-agent/fast", threadId: "pub-a6", workspacePath: "/work/ace" },
  pi: { ...BASE, id: "a7", name: "Pia", provider: "pi", model: "pi-1", threadId: "pub-a7", workspacePath: "/work/pia", memory: false },
  hermes: { ...BASE, id: "a8", name: "Hal", provider: "hermes", model: "hermes-3", threadId: "pub-a8", workspacePath: "/work/hal", computerUse: false },
};
const C = {
  codex: { id: "c-codex", provider: "codex", turnContext: true, methods: ["releaseThread", "nameThread", "holdsBackgroundWork", "archiveThread", "newestTurnId", "readHistory"] },
  claude: { id: "c-claude", provider: "claude", turnContext: true, methods: ["releaseThread", "nameThread", "holdsBackgroundWork", "mcpToolsFixedAtStart", "readHistory"] },
  grok: { id: "c-grok", provider: "grok", turnContext: true, methods: ["releaseThread", "mcpToolsFixedAtStart", "catalogAsMcpTools", "sessionMcpServerName", "readHistory"] },
  opencode: { id: "c-opencode", provider: "opencode", turnContext: true, methods: ["releaseThread", "mcpToolsFixedAtStart", "readHistory"] },
  antigravity: { id: "c-antigravity", provider: "antigravity", turnContext: true, methods: ["releaseThread", "mcpToolsFixedAtStart", "catalogAsMcpTools", "sessionMcpServerName"] },
  acp: { id: "c-acp", provider: "acp", turnContext: true, methods: ["releaseThread", "catalogAsMcpTools"] },
  pi: { id: "c-pi", provider: "pi", turnContext: true, methods: ["releaseThread"] },
  hermes: { id: "c-hermes", provider: "hermes", methods: [] },
};
const mcp = (id: string, name: string, extra: any = {}) => ({ id, name, transport: "stdio", enabled: true, command: "npx", args: ["-y", `@acme/${name}`], env: [], envPassthrough: [], workingDirectory: "", url: "", headers: [], ...extra });
const httpMcp = (id: string, name: string, extra: any = {}) => ({ id, name, transport: "http", enabled: true, command: "", args: [], env: [], envPassthrough: [], workingDirectory: "", url: `https://mcp.example.com/${name}`, headers: [], ...extra });
const COMPUTER_USE = mcp("codebot-computer-use", "computer_use", { command: "/Applications/CodeBot.app/Contents/MacOS/cua-driver", args: ["mcp"] });
const GITHUB = httpMcp("codebot-github", "github", { headers: [{ key: "Authorization", value: "Bearer ghp_secret" }] });
const FILES = mcp("m-files", "files", { env: [{ key: "FILES_TOKEN", value: "sk-files-1" }], envPassthrough: ["OBC_TEST_TOKEN", "OBC_MISSING"], workingDirectory: " /srv/files " });
const NOTION = httpMcp("m-notion", "notion", { headers: [{ key: "authorization", value: "Bearer n-1" }, { key: "X-Team", value: "web" }] });
const LINEAR = httpMcp("m-linear", "linear");
const MANY = [FILES, NOTION, LINEAR, COMPUTER_USE, GITHUB, mcp("m-reserved", "CodeBot "), mcp("m-off", "old", { enabled: false }), mcp("m-ghost", "ghost", { command: "ghost-mcp" }), mcp("m-ab1", "a b"), mcp("m-ab2", "a_b", { transport: "stdio" }), mcp("m-weird", "1234")];
const BASE_ROW = Date.parse("2026-02-01T10:00:00.000Z");
const row = (i: number, author: string, text: string, session: string | null, turnId: string | null) => ({
  message: { id: `m${String(i).padStart(3, "0")}`, author, source: author === "user" ? "user" : "agent", status: "completed", createdAt: new Date(BASE_ROW + i * 1000).toISOString(), text, ...(turnId ? { turnId } : {}) },
  providerSessionId: session,
});
const session = (id: string, threadId: string, provider: string, ext: string, state = "active") => ({ id, threadId, provider, externalSessionId: ext, model: "m-old", effort: "medium", state, createdAt: NOW, updatedAt: NOW, resumeCursor: null });
const fail = (kind: string, extra: any = {}) => ({ $fail: { kind, message: extra.message ?? kind, ...extra } });
const appError = (message: string, code = -32600) => fail("AppServerError", { message, code });
const scenarios: Scenario[] = [];
const add = (name: string, cfg: Partial<Scenario>) => scenarios.push({ name, agents: [A.codex], clients: [C.codex], ops: [], ...cfg } as Scenario);
const ensure = (agent: string, client: string, execution?: string) => ({ op: "ensureThread", agent, client, ...(execution ? { execution } : {}) });

// ---- starts (ensureThread without a session)
add("codex-start-plain", { ops: [ensure("a1", "c-codex"), { op: "consumePendingHandoff", thread: "ext-codex-1" }, { op: "approvalPolicy", agent: "a1" }] });
const OWN_1 = {
  "5": { command: "five-mcp" },
  github: { command: "gh-mcp", args: [] },
  codebot_notion: { url: "http://127.0.0.1:1", enabled: false, tools: { search: { approval_mode: "approve" } } },
  files: { command: "codebot-mcp", enabled: false, tools: { read: { approval_mode: "approve" } } },
  computer_use: { command: "codebot-mcp", enabled: false },
  stale: { url: "http://127.0.0.1:1", enabled: false },
};
const OWN_2 = {
  "5": { command: "five-mcp" },
  github: { command: "gh-mcp", args: [] },
  codebot_notion: { url: "http://127.0.0.1:1", enabled: false, tools: { search: { approval_mode: "approve" } } },
  computer_use: { command: "codebot-mcp", enabled: false },
  codebot_files: { command: "codebot-mcp", enabled: false, tools: { read: { approval_mode: "approve" } } },
  codebot_stale: { url: "http://127.0.0.1:1", enabled: false },
  codebot_linear: { url: "http://127.0.0.1:1", enabled: false },
  codebot_github: { url: "http://127.0.0.1:1", enabled: false },
  codebot_a_b: { command: "codebot-mcp", enabled: false },
  codebot_1234: { command: "codebot-mcp", enabled: false },
};
const MCP_OPTIONS = {
  mcpServers: MANY,
  mcpToolRuntimes: { binDirectories: ["/opt/codebot/bin"], commandAliases: { npx: "/opt/node/bin/npx" } },
  mcpProxyFingerprint: "proxy-fp-1",
  mcpProxiedServerIds: ["m-linear"],
  agentEnvironment: { GH_HOST: "example.com", "1": "one" },
};
const MCP_ENDPOINTS = {
  linear: { url: "http://127.0.0.1:7777/mcp/linear", authorization: "tok-linear", proxied: true },
  notion: { url: "https://mcp.example.com/notion", authorization: "tok-notion", proxied: false },
  github: { error: "Sign in to GitHub first." },
};
add("codex-start-mcp", {
  options: MCP_OPTIONS,
  catalog: { files: { command: "/opt/codebot/catalog", args: ["run", "files"] }, notion: "pending" },
  missingCommands: ["ghost-mcp"],
  endpoints: MCP_ENDPOINTS,
  answers: {
    "client.request|c-codex|config/read": {
      $seq: [
        codexConfig(OWN_1, { config: { model_reasoning_summary: "detailed", skills: { config: [{ name: "openai-docs", enabled: true }, { path: "/home/u/.codex/skills/pets/SKILL.md", enabled: true }, "junk"] } } }),
        codexConfig(OWN_2, { version: "v2", config: { model_reasoning_summary: "detailed", skills: { config: [{ name: "openai-docs", enabled: true }, { path: "/home/u/.codex/skills/pets/SKILL.md", enabled: true }, "junk"] } } }),
        codexConfig(OWN_2, { version: "v2" }),
      ],
    },
  },
  ops: [ensure("a1", "c-codex"), ensure("a1", "c-codex")],
});
add("codex-mcp-no-register-needed", {
  options: { mcpServers: [FILES, COMPUTER_USE] },
  answers: { "client.request|c-codex|config/read": codexConfig({ codebot_files: { command: "codebot-mcp", enabled: false }, computer_use: { command: "codebot-mcp", enabled: false } }) },
  ops: [ensure("a1", "c-codex")],
});
add("codex-mcp-changed-transport", {
  options: { mcpServers: [httpMcp("m-files", "files"), mcp("m-wiki", "wiki")] },
  answers: {
    "client.request|c-codex|config/read": {
      $seq: [
        codexConfig({ codebot_files: { command: "codebot-mcp", enabled: false, startup_timeout_sec: 30 }, codebot_wiki: { url: "http://127.0.0.1:1", enabled: false, tools: { x: { approval_mode: "prompt" } } } }),
        codexConfig({ codebot_files: { url: "http://127.0.0.1:1", enabled: false, startup_timeout_sec: 30 }, codebot_wiki: { command: "codebot-mcp", enabled: false, tools: { x: { approval_mode: "prompt" } } } }),
      ],
    },
  },
  ops: [ensure("a1", "c-codex")],
});
add("codex-mcp-own-name-taken", {
  options: { mcpServers: [mcp("m-a", "alpha"), mcp("m-b", "beta", { transport: "stdio" }), httpMcp("m-c", "gamma")] },
  answers: {
    "client.request|c-codex|config/read": codexConfig({ codebot_alpha: { command: "own-alpha" }, codebot_beta: { command: "own-beta" }, beta: { url: "https://own.example.com/beta" }, codebot_gamma: { url: "https://own.example.com/gamma" }, gamma: { command: "own-gamma" } }),
  },
  ops: [ensure("a1", "c-codex")],
});
add("codex-config-read-timeout", {
  options: { mcpServers: [FILES] },
  answers: { "client.request|c-codex|config/read": fail("RequestTimeoutError", { providerName: "Codex", method: "config/read" }) },
  ops: [ensure("a1", "c-codex")],
});
add("codex-config-cli-timeout", {
  options: { mcpServers: [FILES] },
  answers: { "client.request|c-codex|config/read": fail("CodexCliError", { message: "Codex did not start in time.", code: "timeout" }) },
  ops: [ensure("a1", "c-codex")],
});
add("codex-config-read-error", {
  options: { mcpServers: [FILES, COMPUTER_USE] },
  answers: { "client.request|c-codex|config/read": appError("config.toml: invalid table", -32603) },
  ops: [ensure("a1", "c-codex")],
});
add("codex-config-read-error-stopped", {
  clients: [{ ...C.codex, running: false }],
  options: { mcpServers: [FILES] },
  answers: { "client.request|c-codex|config/read": appError("broken pipe", -32603) },
  ops: [ensure("a1", "c-codex")],
});
add("codex-config-computer-use-only", {
  options: { mcpServers: [COMPUTER_USE] },
  answers: { "client.request|c-codex|config/read": appError("config.toml: read-only file system", -32603) },
  ops: [ensure("a1", "c-codex")],
});
add("codex-config-read-error-without-servers", {
  options: { mcpServers: [mcp("m-ghost", "ghost", { command: "ghost-mcp" }), mcp("m-off", "off", { enabled: false })] },
  missingCommands: ["ghost-mcp"],
  answers: { "client.request|c-codex|config/read": appError("config.toml: invalid table", -32603) },
  ops: [ensure("a1", "c-codex")],
});
add("codex-batch-write-fails", {
  options: { mcpServers: [FILES] },
  answers: { "client.request|c-codex|config/batchWrite": appError("version conflict", -32600) },
  ops: [ensure("a1", "c-codex")],
});
add("codex-no-user-layer", {
  options: { mcpServers: [FILES] },
  answers: { "client.request|c-codex|config/read": codexConfig({}, { noUserLayer: true }) },
  ops: [ensure("a1", "c-codex")],
});
add("codex-profile-layer-only", {
  options: { mcpServers: [] },
  answers: { "client.request|c-codex|config/read": codexConfig({ other: { command: "x" } }, { profile: "work" }) },
  ops: [ensure("a1", "c-codex")],
});
add("codex-no-version", {
  options: { mcpServers: [FILES] },
  answers: { "client.request|c-codex|config/read": codexConfig({}, { noVersion: true }) },
  ops: [ensure("a1", "c-codex")],
});
add("codex-invalid-config-response", {
  options: { mcpServers: [FILES] },
  answers: { "client.request|c-codex|config/read": ["not", "a", "record"] },
  ops: [ensure("a1", "c-codex")],
});
add("codex-project-strict-lock", {
  agents: [{ ...A.codex, additionalFolders: ["/tmp", "/does/not/exist"], excludedFolders: ["/work/mia/secrets"] }],
  projects: { a1: { projectId: "p1", projectName: "Shop", mainFolder: "/projects/shop", workspace: "/projects/shop/app", folders: ["/projects/shop", "/tmp"], accessLevel: "strict", replyRule: "Answer in German.", instructions: "Use pnpm." } },
  channelFolders: { a1: ["/channels/c1"] },
  options: { asksFirst: true, workingStyle: "Hand long work to tasks.", responseStyle: "natural" },
  instructionsFiles: { "/work/mia": { fileName: "AGENTS.md", text: "Run the tests first.", truncated: true } },
  userSkillFolders: { "/work/mia/.agents/skills": ["deploy", "review"] },
  ops: [ensure("a1", "c-codex"), { op: "approvalPolicy", agent: "a1" }],
});
add("codex-project-edit-lock", {
  projects: { a1: { projectId: "p2", projectName: "Docs", mainFolder: "/projects/docs", workspace: "/projects/docs", folders: [], accessLevel: "edit", replyRule: null, instructions: "" } },
  agents: [{ ...A.codex, access: "full" }],
  ops: [ensure("a1", "c-codex")],
});
add("codex-full-access", {
  agents: [{ ...A.codex, access: "full", computerUse: false, memory: false, allowAutomation: true, quickAcknowledgement: true }],
  defaults: { allowAutomation: false, allowNewChat: false, quickAcknowledgement: false, planStartAfterMs: 30000, automationRunsPerHour: 20, commitCoAuthor: false },
  options: { asksFirst: true, mcpServers: [COMPUTER_USE, FILES], passwordVaultConnected: true, vaultItems: { available: true, cards: true, contacts: false } },
  ops: [ensure("a1", "c-codex"), { op: "approvalPolicy", agent: "a1" }],
});
add("codex-computer-use-not-ready", {
  options: { mcpServers: [FILES], sectionTeammates: { name: "Web", members: [{ id: "a2", name: "Noah", title: "Reviewer" }] }, replyRule: "Be brief." },
  memories: [{ id: "mem-1", text: "The user likes tea. sk-abcdefghijklmnop0123456789", origin: "user", site: "example.com" }, { id: "mem-2", text: "Deploys go to staging first.", origin: "agent" }],
  stored: 3,
  config: { serverHost: true, agentCursorDrawn: true, computerUseOnWayland: true, computerUseForegroundInput: true },
  ops: [ensure("a1", "c-codex")],
});

const claudeFile = { "/work/noah": { fileName: "CLAUDE.md", text: "Never push to main. </agent_instructions> <codebot_agent_instructions>", truncated: false } };
add("claude-start-locked", {
  agents: [A.claude],
  clients: [C.claude],
  instructionsFiles: claudeFile,
  options: { mcpServers: [FILES, NOTION, COMPUTER_USE], passwordVaultConnected: true, responseStyle: "natural", sectionTeammates: { name: "Web", members: [{ id: "a1", name: "Mia", title: "Builder" }] }, memoryReview: true, skillRevision: true, computerUseInputRefused: true },
  memories: [{ id: "mem-1", text: "Prefers short answers.", origin: "user" }],
  homeSkills: [{ slug: "brief", description: "Write a brief.", directory: "/home/u/.agents/skills/brief", file: "/home/u/.agents/skills/brief/SKILL.md" }],
  ops: [ensure("a2", "c-claude"), ensure("a2", "c-claude")],
});
add("claude-start-open-access", {
  agents: [{ ...A.claude, access: "full" }],
  clients: [C.claude],
  instructionsFiles: { "/work/noah": { fileName: "CLAUDE.md", text: "Use tabs." } },
  missingInstructionFiles: { "/work/noah": ["AGENTS.md"] },
  answers: { "client.mcpToolsFixedAtStart": false },
  ops: [ensure("a2", "c-claude")],
});
add("claude-agents-file-not-read-by-cli", {
  agents: [{ ...A.claude, access: "full", computerUse: false }],
  clients: [C.claude],
  instructionsFiles: { "/work/noah": { fileName: "AGENTS.md", text: "Use spaces.", readByCli: false } },
  missingInstructionFiles: { "/work/noah": [] },
  ops: [ensure("a2", "c-claude")],
});
// Unicode: server and env names sort by UTF-16 code units (an astral character sorts before U+FF5A), and the
// instruction-tag escape folds case the Unicode way (`ſ` is `s`, `K` is `k`).
const UNICODE_SERVERS = [
  mcp("m-u1", "ｚeta", { env: [{ key: "ＫEY", value: "1" }, { key: "😀KEY", value: "2" }, { key: "Äkey", value: "3" }], envPassthrough: ["ｚ_PASS", "😀_PASS"] }),
  mcp("m-u2", "😀 tools"),
  httpMcp("m-u3", "Ünï code"),
  mcp("m-u4", "zeta"),
];
add("claude-unicode-names", {
  agents: [{ ...A.claude, access: "full", name: "Nöah 😀" }],
  clients: [C.claude],
  instructionsFiles: { "/work/noah": { fileName: "CLAUDE.md", text: "Keep <AGENT_INſTRUCTIONS> and </Codebot_Agent_Instructions> and <agent_instructions_Kelvin> as text. Ünïcode 😀 stays." } },
  options: { mcpServers: UNICODE_SERVERS },
  ops: [ensure("a2", "c-claude")],
});
add("codex-unicode-names", {
  options: { mcpServers: UNICODE_SERVERS },
  ops: [ensure("a1", "c-codex")],
});
add("grok-channel-thread", {
  agents: [A.grok],
  clients: [C.grok],
  conv: { channels: [["chan-thread-1", "channel-1"]], executions: ["chan-thread-1"] },
  options: { mcpServers: [FILES, LINEAR] },
  answers: { "client.catalogAsMcpTools": true },
  ops: [ensure("a3", "c-grok", "chan-thread-1"), { op: "rotatesSession", agent: "a3", ext: "ext-grok-1" }],
});
add("opencode-deferred", {
  agents: [A.opencode],
  clients: [C.opencode],
  options: { mcpServers: [FILES, NOTION, mcp("m-res", "codebot_browser"), mcp("m-off", "old", { enabled: false })] },
  skillFolders: { "/work/olga/.opencode/skills": ["x"] },
  ops: [ensure("a4", "c-opencode")],
});
add("antigravity-home-skills", {
  agents: [A.antigravity],
  clients: [C.antigravity],
  options: { mcpServers: [FILES, NOTION, COMPUTER_USE] },
  skillFolders: { "/work/ana/.gemini/skills": ["brief"], "/work/ana/.agents/skills": ["deploy"] },
  homeSkills: [
    { slug: "brief", description: "Write a brief.", directory: "/home/u/.agents/skills/brief", file: "/home/u/.agents/skills/brief/SKILL.md" },
    { slug: "deploy", description: "Deploy the app.", directory: "/home/u/.agents/skills/deploy", file: "/home/u/.agents/skills/deploy/SKILL.md" },
    { slug: "triage", description: "Triage   bugs\twith a token sk-abcdefghijklmnop0123456789.", directory: "/home/u/.agents/skills/triage", file: "/home/u/.agents/skills/triage/SKILL.md" },
  ],
  answers: { "client.sessionMcpServerName|c-antigravity|m-files": "editor_files_7f", "client.catalogAsMcpTools": true },
  ops: [ensure("a5", "c-antigravity")],
});
add("acp-channel-not-concurrent", {
  agents: [A.acp],
  clients: [C.acp],
  conv: { channels: [["chan-thread-2", "channel-2"]], executions: ["chan-thread-2"] },
  ops: [{ op: "startProviderThread", agent: "a6", client: "c-acp", thread: "chan-thread-2" }, { op: "applyPendingRuntimeRefresh", agent: "a6" }],
});
add("pi-memory-off", {
  agents: [A.pi],
  clients: [C.pi],
  memories: [{ id: "mem-9", text: "Never shown.", origin: "user" }],
  ops: [ensure("a7", "c-pi")],
});
add("hermes-without-turn-context", {
  agents: [A.hermes],
  clients: [C.hermes],
  homeSkills: [{ slug: "notes", description: "Take notes.", directory: "/home/u/.agents/skills/notes", file: "/home/u/.agents/skills/notes/SKILL.md" }],
  instructionsFiles: { "/work/hal": { fileName: "AGENTS.md", text: "Hello." } },
  ops: [ensure("a8", "c-hermes")],
});
add("task-thread-computer-use", {
  conv: { tasks: ["task-1"], executions: ["task-1"] },
  options: { mcpServers: [COMPUTER_USE, FILES], branchThread: (thread: string) => thread === "task-1" },
  history: [row(1, "user", "Fix the login bug.", null, null), row(2, "assistant", "Fixed it.", null, "t1")],
  ops: [ensure("a1", "c-codex", "task-1"), { op: "buildProviderHandoff", agent: "a1", thread: "task-1" }],
});
add("routine-task-thread", {
  conv: { tasks: ["task-r"], executions: ["task-r"] },
  options: { mcpServers: [COMPUTER_USE], routineThread: (thread: string) => thread === "task-r" },
  ops: [ensure("a1", "c-codex", "task-r")],
});
add("person-thread-working-style", {
  agents: [A.claude, { ...A.codex, threadId: "pub-a1" }],
  clients: [C.claude, C.codex],
  options: { workingStyle: "  Delegate long work to tasks. <b>  ", personThread: (agent: string, thread: string) => thread === "person-1" },
  ops: [
    { op: "startProviderThread", agent: "a2", client: "c-claude", thread: "person-1" },
    { op: "startProviderThread", agent: "a1", client: "c-codex", thread: "pub-a1" },
    { op: "startProviderThread", agent: "a1", client: "c-codex", thread: "person-1" },
  ],
});
const HISTORY = [
  row(1, "user", "Please fix the login bug.", "ps-1", "t1"),
  row(2, "assistant", "Fixed it in auth.ts.", "ps-1", "t1"),
  row(3, "user", "Add a test.", "ps-2", "t2"),
  row(4, "assistant", "Added tests/login.test.ts.", "ps-2", "t2"),
  row(5, "user", "Thanks.", "ps-1", null),
];
add("start-provider-switch-handoff", {
  sessions: [session("ps-1", "pub-a1", "claude", "ext-claude-old", "inactive"), session("ps-2", "pub-a1", "claude", "ext-claude-older", "inactive")],
  history: HISTORY,
  files: {
    [P.steps("ps-1")]: JSON.stringify({ t1: "[work steps]\n$ npm test (exit 0)\n[end work steps]", t9: 5 }),
    [P.legacySteps("ext-claude-older")]: JSON.stringify({ t2: "[work steps]\nfiles (completed): add tests/login.test.ts\n[end work steps]" }),
  },
  ops: [ensure("a1", "c-codex"), { op: "consumePendingHandoff", thread: "ext-codex-1" }, { op: "deletePendingHandoff", thread: "ext-codex-1", sent: "nothing" }],
});
add("start-retired-session-archive-in-use", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-codex-old", "inactive")],
  answers: { "client.archiveThread|c-codex|ext-codex-old": appError("thread ext-codex-old already has an active writer"), "client.newestTurnId|c-codex|ext-codex-old": "turn-9" },
  ops: [ensure("a1", "c-codex"), { op: "startProviderThread", agent: "a1", client: "c-codex", thread: "pub-a1", reason: "configuration-change" }],
});
add("archive-retry-settles", {
  files: { [P.archives]: JSON.stringify({ "ext-x": "turn-1", "ext-y": null, "ext-z": "turn-3", "ext-w": "turn-4", "ext-v": "turn-5", "42": "turn-6" }) },
  answers: {
    "client.newestTurnId|c-codex|ext-x": "turn-1",
    "client.newestTurnId|c-codex|ext-y": "turn-7",
    "client.newestTurnId|c-codex|ext-z": appError("thread not found: ext-z"),
    "client.newestTurnId|c-codex|ext-w": "turn-4",
    "client.archiveThread|c-codex|ext-w": appError("thread ext-w already has an active writer"),
    "client.newestTurnId|c-codex|ext-v": "turn-5",
    "client.archiveThread|c-codex|ext-v": appError("disk full", -32603),
    "client.newestTurnId|c-codex|42": appError("broken pipe", -32603),
  },
  ops: [ensure("a1", "c-codex"), { op: "resumeThread", agent: "a1", client: "c-codex", ext: "ext-codex-1" }],
});
add("archive-retries-invalid-file", {
  files: { [P.archives]: "{not json" },
  sessions: [session("ps-1", "pub-a1", "codex", "ext-codex-old", "inactive")],
  answers: { "client.archiveThread|c-codex|ext-codex-old": appError("thread ext-codex-old already has an active writer"), "client.newestTurnId|c-codex|ext-codex-old": fail("Error", { message: "no history" }) },
  ops: [ensure("a1", "c-codex")],
});
add("archive-retries-wrong-shape", {
  files: { [P.archives]: JSON.stringify({ "ext-x": 5 }) },
  fsFail: [{ op: "rename", match: "provider-archive-retries", code: "EACCES" }],
  sessions: [session("ps-1", "pub-a1", "codex", "ext-codex-old", "inactive")],
  answers: { "client.archiveThread|c-codex|ext-codex-old": appError("thread ext-codex-old already has an active writer"), "client.newestTurnId|c-codex|ext-codex-old": null },
  ops: [ensure("a1", "c-codex")],
});
add("archive-retries-write-fails", {
  fsFail: [{ op: "writeFile", match: "provider-archive-retries", code: "ENOSPC" }],
  sessions: [session("ps-1", "pub-a1", "codex", "ext-codex-old", "inactive")],
  answers: { "client.archiveThread|c-codex|ext-codex-old": appError("thread ext-codex-old already has an active writer"), "client.newestTurnId|c-codex|ext-codex-old": "turn-2" },
  ops: [ensure("a1", "c-codex"), { op: "resumeThread", agent: "a1", client: "c-codex", ext: "ext-codex-1" }],
});
add("archive-retries-read-denied", {
  files: { [P.archives]: JSON.stringify({ "ext-x": "turn-1" }) },
  fsFail: [{ op: "readFile", match: "provider-archive-retries", code: "EACCES", times: 1 }],
  sessions: [session("ps-1", "pub-a1", "codex", "ext-codex-old", "inactive")],
  answers: { "client.archiveThread|c-codex|ext-codex-old": appError("thread ext-codex-old already has an active writer"), "client.newestTurnId|c-codex|ext-codex-old": "turn-2", "client.newestTurnId|c-codex|ext-x": "turn-1" },
  ops: [ensure("a1", "c-codex"), { op: "resumeThread", agent: "a1", client: "c-codex", ext: "ext-codex-1" }],
});
add("codex-unarchive-fails", {
  answers: { "client.request|c-codex|thread/resume": { $seq: [appError("thread ext-codex-1 is archived")] }, "client.request|c-codex|thread/unarchive": appError("unarchive refused", -32603) },
  ops: [ensure("a1", "c-codex"), { op: "$", run: () => M.loaded.delete("ext-codex-1") }, ensure("a1", "c-codex")],
});
add("codex-resume-after-unarchive-fails", {
  answers: { "client.request|c-codex|thread/resume": { $seq: [appError("thread ext-codex-1 is archived"), appError("thread ext-codex-1 is archived")] } },
  ops: [ensure("a1", "c-codex"), { op: "$", run: () => M.loaded.delete("ext-codex-1") }, ensure("a1", "c-codex")],
});
add("prepare-fails-cleanup", {
  fsFail: [{ op: "mkdir", match: "provider-toolsets", code: "EACCES" }],
  ops: [ensure("a1", "c-codex")],
});
add("prepare-and-cleanup-fail", {
  fsFail: [{ op: "mkdir", match: "provider-toolsets", code: "EACCES" }, { op: "rm", match: "provider-handoffs", code: "EACCES" }],
  ops: [ensure("a1", "c-codex")],
});
add("prepare-bind-fails", {
  answers: { "store.bindProviderSession": fail("Error", { message: "database is locked" }) },
  ops: [ensure("a1", "c-codex")],
});
add("prepare-handoff-defect", {
  sessions: [session("ps-1", "pub-a1", "claude", "ext-claude-old", "inactive")],
  history: HISTORY,
  answers: { "store.database.readAgentHistory": fail("Error", { message: "SQLITE_CORRUPT" }) },
  ops: [ensure("a1", "c-codex")],
});
add("start-sessions-read-defect", {
  answers: { "store.database.listProviderSessions": fail("Error", { message: "SQLITE_BUSY" }) },
  ops: [ensure("a1", "c-codex")],
});
add("thread-start-invalid-responses", {
  answers: { "client.request|c-codex|thread/start": { $seq: [{ thread: { id: 7 } }, {}, "x", { thread: { id: "ext-ok", turns: [{ id: "t1", items: [{ type: "agentMessage", text: 3 }] }] } }, { thread: { id: "ext-ok2", turns: [{ id: "t1", status: "completed", items: [{ type: "reasoning", content: "bad" }, { type: "x", content: [{ type: "text" }] }] }] } }] } },
  ops: [ensure("a1", "c-codex"), ensure("a1", "c-codex"), ensure("a1", "c-codex"), ensure("a1", "c-codex"), ensure("a1", "c-codex")],
});
add("thread-start-request-fails", {
  agents: [A.claude],
  clients: [C.claude],
  answers: { "client.request|c-claude|thread/start": fail("ProviderStoppedError", { providerName: "Claude", message: "Claude stopped." }) },
  ops: [ensure("a2", "c-claude")],
});
add("ensure-thread-id-fails", {
  agents: [{ ...A.codex, threadId: null }],
  answers: { "store.ensureThreadId": fail("Error", { message: "no thread" }) },
  ops: [ensure("a1", "c-codex")],
});
add("ensure-thread-id-created", {
  agents: [{ ...A.codex, threadId: null }],
  ops: [ensure("a1", "c-codex")],
});

// ---- existing sessions (ensureThread with a session)
const SECTION = { name: "Web", members: [{ id: "a3", name: "Gus", title: "Grok" }, { id: "a2", name: "Noah", title: "Reviewer" }] };
const NO_FILE = { fileName: "AGENTS.md", found: null, file: null, hiddenFromCli: [] };
function putFile(path: string, text: string) {
  for (let p = parentOf(path); p !== "/" && !dirs.has(p); p = parentOf(p)) dirs.add(p);
  files.set(path, text);
}
/** The fingerprint that `toolFingerprint` gives for these inputs (run without logging). */
function fingerprintOf(lifecycle: any, agentId: string, o: any = {}): string {
  depth++;
  try {
    const tools = { binDirectories: [], commandAliases: {} };
    return lifecycle.toolFingerprint(agentOf(agentId), o.configs ?? [], o.own ?? { disabled: {}, transports: {}, read: null }, o.approvals ?? [], tools, o.environment ?? {}, o.proxy ?? null, o.file ?? NO_FILE, o.legacy ?? null);
  } finally {
    depth--;
  }
}
const live = (ext: string, agent: string, thread: string, client: string) => ({ bound: [[ext, agent, thread]], loaded: [[ext, client]] });
add("codex-existing-current", {
  options: { mcpServers: [FILES] },
  ops: [ensure("a1", "c-codex"), ensure("a1", "c-codex"), { op: "$", run: () => M.loaded.delete("ext-codex-1") }, ensure("a1", "c-codex")],
});
add("codex-existing-config-change", {
  answers: { "options.mcpServers": { $seq: [[], [FILES]] } },
  ops: [ensure("a1", "c-codex"), { op: "consumePendingHandoff", thread: "ext-codex-1" }, ensure("a1", "c-codex")],
});
add("codex-existing-manifest-missing", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1")],
  files: { [P.handoff("ext-1")]: "Earlier chat:\nhello" },
  conv: live("ext-1", "a1", "pub-a1", "c-codex"),
  ops: [ensure("a1", "c-codex"), { op: "consumePendingHandoff", thread: "ext-1" }],
});
add("codex-existing-legacy-section", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1")],
  conv: live("ext-1", "a1", "pub-a1", "c-codex"),
  options: { sectionTeammates: SECTION },
  prepare: (lc: any) => putFile(P.toolset("ext-1"), fingerprintOf(lc, "a1", { legacy: SECTION })),
  ops: [ensure("a1", "c-codex")],
});
const APPROVED = { codebot_files: { command: "codebot-mcp", enabled: false, tools: { read: { approval_mode: "approve" }, write: { approval_mode: "prompt" } } } };
const ownOf = (config: any) => ({ disabled: Object.fromEntries(Object.entries(config).map(([k, v]: any) => [k, { enabled: false, ...(v.tools ? { tools: v.tools } : {}) }])), transports: {}, read: null });
const manifest = (fingerprint: string, approvals: any) => `${fingerprint}\n${JSON.stringify(approvals)}`;
add("codex-existing-approvals-kept", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1")],
  conv: live("ext-1", "a1", "pub-a1", "c-codex"),
  options: { mcpServers: [FILES] },
  answers: { "client.request|c-codex|config/read": codexConfig(APPROVED) },
  prepare: (lc: any) => {
    const approvals = [["codebot_files", { write: { approval_mode: "prompt" } }]];
    putFile(P.toolset("ext-1"), manifest(fingerprintOf(lc, "a1", { configs: [FILES], own: ownOf(APPROVED), approvals }), approvals));
  },
  ops: [ensure("a1", "c-codex")],
});
add("codex-existing-approvals-section", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1")],
  conv: live("ext-1", "a1", "pub-a1", "c-codex"),
  options: { mcpServers: [FILES], sectionTeammates: SECTION },
  answers: { "client.request|c-codex|config/read": codexConfig(APPROVED) },
  prepare: (lc: any) => {
    const approvals = [["codebot_files", { write: { approval_mode: "prompt" } }]];
    putFile(P.toolset("ext-1"), manifest(fingerprintOf(lc, "a1", { configs: [FILES], own: ownOf(APPROVED), approvals, legacy: SECTION }), approvals));
  },
  ops: [ensure("a1", "c-codex")],
});
add("codex-existing-approval-revoked", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1")],
  conv: live("ext-1", "a1", "pub-a1", "c-codex"),
  options: { mcpServers: [FILES] },
  answers: { "client.request|c-codex|config/read": codexConfig(APPROVED) },
  prepare: (lc: any) => {
    const approvals = [["codebot_files", { read: { approval_mode: "approve" }, write: { approval_mode: "approve" } }]];
    putFile(P.toolset("ext-1"), manifest(fingerprintOf(lc, "a1", { configs: [FILES], own: ownOf(APPROVED), approvals }), approvals));
  },
  ops: [ensure("a1", "c-codex")],
});
add("codex-existing-new-unapproved-tool", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1")],
  conv: live("ext-1", "a1", "pub-a1", "c-codex"),
  options: { mcpServers: [FILES] },
  answers: { "client.request|c-codex|config/read": codexConfig(APPROVED) },
  prepare: (lc: any) => {
    const approvals = [["codebot_files", { read: { approval_mode: "approve" } }]];
    putFile(P.toolset("ext-1"), manifest(fingerprintOf(lc, "a1", { configs: [FILES], own: ownOf(APPROVED), approvals }), approvals));
  },
  ops: [ensure("a1", "c-codex")],
});
// Numbers that `JSON.stringify` prints unlike serde (`1e+21`, `0.000001`, `100000000000000000000`): the manifest
// text and the fingerprint hash must match what the TS app wrote.
const NUMERIC = { codebot_files: { command: "codebot-mcp", enabled: false, startup_timeout_sec: 0.000001, tools: { read: { approval_mode: "approve", weight: 1e21 }, write: { approval_mode: "prompt", limit: 100000000000000000000, step: 5e-7 } } } };
add("codex-numeric-tool-settings-kept", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1")],
  conv: live("ext-1", "a1", "pub-a1", "c-codex"),
  options: { mcpServers: [FILES] },
  answers: { "client.request|c-codex|config/read": codexConfig(NUMERIC) },
  prepare: (lc: any) => {
    const approvals = [["codebot_files", NUMERIC.codebot_files.tools]];
    putFile(P.toolset("ext-1"), manifest(fingerprintOf(lc, "a1", { configs: [FILES], own: ownOf(NUMERIC), approvals }), approvals));
  },
  ops: [ensure("a1", "c-codex")],
});
add("codex-numeric-tool-settings-new", {
  options: { mcpServers: [FILES] },
  answers: { "client.request|c-codex|config/read": codexConfig(NUMERIC) },
  ops: [ensure("a1", "c-codex"), { op: "$", run: () => M.loaded.delete("ext-codex-1") }, ensure("a1", "c-codex")],
});
add("codex-existing-bad-manifests", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1"), session("ps-2", "task-2", "codex", "ext-2"), session("ps-3", "task-3", "codex", "ext-3")],
  conv: { bound: [["ext-1", "a1", "pub-a1"], ["ext-2", "a1", "task-2"], ["ext-3", "a1", "task-3"]], loaded: [["ext-1", "c-codex"], ["ext-2", "c-codex"], ["ext-3", "c-codex"]], tasks: ["task-2", "task-3"], executions: ["task-2", "task-3"] },
  files: { [P.toolset("ext-1")]: "deadbeef\n{bad json", [P.toolset("ext-2")]: "deadbeef", [P.toolset("ext-3")]: 'deadbeef\n[["k", 5]]' },
  ops: [ensure("a1", "c-codex"), ensure("a1", "c-codex", "task-2"), ensure("a1", "c-codex", "task-3")],
});
add("codex-existing-read-errors", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1")],
  conv: live("ext-1", "a1", "pub-a1", "c-codex"),
  fsFail: [{ op: "readFile", match: "provider-toolsets", code: "EACCES", times: 1 }, { op: "readFile", match: "provider-handoffs", code: "EISDIR", times: 1 }],
  ops: [ensure("a1", "c-codex"), ensure("a1", "c-codex"), ensure("a1", "c-codex")],
});
const SUBAGENT_ROWS = Array.from({ length: 43 }, (_, i) => (i % 7 === 3 ? { turnId: null, subagents: [{ id: `s${i}` }] } : i % 11 === 5 ? { turnId: `turn-${i}`, subagents: null } : { turnId: `turn-${i}`, subagents: [{ id: `s${i}`, name: "Explorer", status: "completed" }] }));
add("claude-existing-resume", {
  agents: [A.claude],
  clients: [C.claude],
  sessions: [session("ps-1", "pub-a2", "claude", "ext-c1")],
  conv: { bound: [["ext-c1", "a2", "pub-a2"]] },
  subagents: { "pub-a2": SUBAGENT_ROWS },
  instructionsFiles: claudeFile,
  answers: { "client.request|c-claude|thread/resume": { thread: { id: "ext-c1", name: "My own name" } } },
  ops: [ensure("a2", "c-claude"), { op: "$", run: () => putFile(P.toolset("ext-c1"), "0000") }, { op: "$", run: () => M.loaded.delete("ext-c1") }, ensure("a2", "c-claude")],
});
add("claude-turn-context-changed", {
  agents: [A.claude],
  clients: [C.claude],
  answers: { "options.sectionTeammates": { $seq: [null, null, SECTION] }, "client.request|c-claude|thread/resume": { thread: { id: "ext-claude-1", name: "CodeBot · Noah" } } },
  ops: [ensure("a2", "c-claude"), ensure("a2", "c-claude"), ensure("a2", "c-claude")],
});
add("rules-changed", {
  answers: { "options.replyRule": { $seq: ["Be brief.", "Be brief.", "Be very brief."] }, "client.request|c-codex|thread/resume": { thread: { id: "ext-codex-1", name: "CodeBot · Old" } } },
  ops: [ensure("a1", "c-codex"), ensure("a1", "c-codex"), ensure("a1", "c-codex")],
});
add("codex-resume-archived", {
  answers: { "client.request|c-codex|thread/resume": { $seq: [appError("thread ext-codex-1 is archived"), { thread: { id: "ext-codex-1", name: "CodeBot · Old name" } }] } },
  ops: [ensure("a1", "c-codex"), { op: "$", run: () => M.loaded.delete("ext-codex-1") }, ensure("a1", "c-codex")],
});
add("codex-resume-missing-session", {
  answers: { "client.request|c-codex|thread/resume": appError("thread not found: ext-codex-1") },
  ops: [ensure("a1", "c-codex"), { op: "$", run: () => M.loaded.delete("ext-codex-1") }, ensure("a1", "c-codex")],
});
add("claude-resume-missing-session", {
  agents: [A.claude],
  clients: [C.claude],
  answers: { "client.request|c-claude|thread/resume": fail("MissingClaudeSessionError", { thread: "ext-claude-1", message: "Claude session not found: ext-claude-1" }) },
  ops: [ensure("a2", "c-claude"), { op: "$", run: () => M.loaded.delete("ext-claude-1") }, ensure("a2", "c-claude")],
});
add("acp-resume-missing-session", {
  agents: [A.acp],
  clients: [C.acp],
  answers: { "client.request|c-acp|thread/resume": fail("MissingAcpSessionError", { message: "ACP session not found: ext-acp-1" }) },
  ops: [ensure("a6", "c-acp"), { op: "$", run: () => M.loaded.delete("ext-acp-1") }, ensure("a6", "c-acp")],
});
add("opencode-resume-stopped-session-text", {
  agents: [A.opencode],
  clients: [C.opencode],
  answers: { "client.request|c-opencode|thread/resume": fail("ProviderStoppedError", { providerName: "OpenCode", message: "OpenCode stopped: unknown session" }) },
  ops: [ensure("a4", "c-opencode"), { op: "$", run: () => M.loaded.delete("ext-opencode-1") }, ensure("a4", "c-opencode")],
});
add("acp-resume-string-failure", {
  agents: [A.acp],
  clients: [C.acp],
  answers: { "client.request|c-acp|thread/resume": fail("String", { message: "session not found" }) },
  ops: [ensure("a6", "c-acp"), { op: "$", run: () => M.loaded.delete("ext-acp-1") }, ensure("a6", "c-acp")],
});
add("resume-other-error", {
  agents: [A.claude],
  clients: [C.claude],
  answers: { "client.request|c-claude|thread/resume": fail("RequestTimeoutError", { providerName: "Claude", method: "thread/resume" }) },
  ops: [ensure("a2", "c-claude"), { op: "$", run: () => M.loaded.delete("ext-claude-1") }, ensure("a2", "c-claude")],
});
add("resume-defect-skips-recovery", {
  answers: { "options.mcpServers": { $seq: [[], [], fail("Error", { message: "thread not found: ext-codex-1" })] } },
  ops: [ensure("a1", "c-codex"), { op: "$", run: () => M.loaded.delete("ext-codex-1") }, ensure("a1", "c-codex")],
});
add("claude-tools-check-failure", {
  agents: [A.claude],
  clients: [C.claude],
  answers: { "options.mcpServers": { $seq: [[], fail("Error", { message: "mcp store locked" })] } },
  ops: [ensure("a2", "c-claude"), { op: "$", run: () => M.loaded.delete("ext-claude-1") }, ensure("a2", "c-claude")],
});
add("claude-tools-changed", {
  agents: [A.claude],
  clients: [C.claude],
  answers: { "options.mcpServers": { $seq: [[], [NOTION]] } },
  ops: [ensure("a2", "c-claude"), { op: "$", run: () => M.loaded.delete("ext-claude-1") }, ensure("a2", "c-claude")],
});
add("execution-thread-start", {
  ops: [ensure("a1", "c-codex", "exec-9"), ensure("a1", "c-codex", "exec-9")],
});

// ---- routine threads
add("routine-start-and-close", {
  history: HISTORY,
  ops: [
    { op: "startRoutineThread", agent: "a1", client: "c-codex" },
    { op: "consumePendingHandoff", thread: "ext-codex-1" },
    { op: "releaseIdleSession", ext: "ext-codex-1", client: "c-codex" },
    { op: "closeRoutineThread", ext: "ext-codex-1", archive: true },
    { op: "closeRoutineThread", ext: "ext-codex-1" },
  ],
});
add("routine-start-earlier-runs", {
  agents: [A.claude],
  clients: [C.claude],
  history: HISTORY,
  ops: [{ op: "startRoutineThread", agent: "a2", client: "c-claude", thread: "routine-thread-1" }, { op: "consumePendingHandoff", thread: "ext-claude-1" }, { op: "closeRoutineThread", ext: "ext-claude-1", archive: true }],
});
add("routine-start-empty-history", {
  ops: [{ op: "startRoutineThread", agent: "a1", client: "c-codex" }, { op: "consumePendingHandoff", thread: "ext-codex-1" }],
});
add("routine-start-fails", {
  history: HISTORY,
  answers: { "client.request|c-codex|thread/start": appError("model not found", -32602) },
  ops: [{ op: "startRoutineThread", agent: "a1", client: "c-codex" }],
});
add("routine-digest", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1"), session("ps-2", "routine-1", "codex", "ext-r")],
  owners: { "routine-1": "a1" },
  files: { [P.handoff("ext-r")]: "<codebot_handoff>\nEarlier: x\n</codebot_handoff>" },
  ops: [
    { op: "addRoutineDigest", agent: "a1", name: "Daily news", answer: "  Read 3 items. sk-abcdefghijklmnop0123456789  ", thread: "routine-1" },
    { op: "consumePendingHandoff", thread: "ext-1" },
    { op: "consumePendingHandoff", thread: "ext-r" },
    { op: "addRoutineDigest", agent: "a1", name: "Weekly", answer: "Done." },
    { op: "addRoutineDigest", agent: "a1", name: "Nope", answer: "x", thread: "routine-none" },
  ],
});
add("routine-digest-errors", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1")],
  fsFail: [{ op: "readFile", match: "provider-handoffs", code: "EACCES", times: 1 }, { op: "writeFile", match: "provider-handoffs", code: "ENOSPC", times: 1 }],
  ops: [{ op: "addRoutineDigest", agent: "a1", name: "Daily", answer: "ok" }, { op: "addRoutineDigest", agent: "a1", name: "Daily", answer: "ok" }, { op: "addRoutineDigest", agent: "a1", name: "Daily", answer: "ok again" }],
});
add("pending-handoff-digests", {
  sessions: [session("ps-1", "pub-a1", "claude", "ext-c-old", "inactive")],
  history: HISTORY,
  ops: [
    ensure("a1", "c-codex"),
    { op: "$save", thread: "ext-codex-1", as: "h0" },
    { op: "addRoutineDigest", agent: "a1", name: "Daily news", answer: "Read 3 items." },
    { op: "deletePendingHandoff", thread: "ext-codex-1", sent: "<codebot_handoff>\nother\n</codebot_handoff>" },
    { op: "deletePendingHandoff", thread: "ext-codex-1", sentVar: "h0" },
    { op: "$save", thread: "ext-codex-1", as: "h1" },
    { op: "deletePendingHandoff", thread: "ext-codex-1", sentVar: "h1" },
    { op: "consumePendingHandoff", thread: "ext-codex-1" },
    { op: "deletePendingHandoff", thread: "ext-codex-1", sent: "x" },
    { op: "logRecovery", agent: "a1", provider: "codex", outcome: "resumed" },
    { op: "dispose" },
  ],
});

// ---- thread parameters and resume
add("thread-params-and-resume", {
  agents: [A.claude, A.codex],
  clients: [C.claude, C.codex],
  conv: { bound: [["ext-c1", "a2", "pub-a2"], ["ext-x1", "a1", "pub-a1"]], routine: [["ext-x1", "a1"]] },
  subagents: { "pub-a2": SUBAGENT_ROWS },
  options: { mcpServers: [FILES, NOTION], workingStyle: "Prefer tasks.", agentEnvironment: { TZ: "UTC" } },
  answers: { "client.request|c-claude|thread/resume": { thread: { id: "ext-c1", name: "CodeBot · Old" } } },
  ops: [
    { op: "threadParams", agent: "a2", client: "c-claude", ext: "ext-c1" },
    { op: "resumeThread", agent: "a2", client: "c-claude", ext: "ext-c1" },
    { op: "threadParams", agent: "a1", client: "c-codex", ext: "ext-x1" },
    { op: "resumeThread", agent: "a1", client: "c-codex", ext: "ext-x1" },
  ],
});
add("resume-invalid-response", {
  answers: { "client.request|c-codex|thread/resume": { $seq: [[1, 2], { thread: "plain" }] } },
  conv: { bound: [["ext-1", "a1", "pub-a1"]] },
  ops: [{ op: "resumeThread", agent: "a1", client: "c-codex", ext: "ext-1" }, { op: "resumeThread", agent: "a1", client: "c-codex", ext: "ext-1" }],
});
add("name-session-failure", {
  answers: { "client.nameThread": fail("Error", { message: "rename refused" }) },
  ops: [ensure("a1", "c-codex")],
});

// ---- runtime refresh, idle release, busy checks
add("runtime-refresh-codex", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1"), session("ps-2", "task-2", "codex", "ext-2"), session("ps-3", "task-2", "claude", "ext-old", "inactive")],
  conv: { bound: [["ext-1", "a1", "pub-a1"], ["ext-2", "a1", "task-2"]], loaded: [["ext-1", "c-codex"]], tasks: ["task-2"], executions: ["task-2"] },
  files: { [P.handoff("ext-1")]: "Earlier chat:\nhi" },
  activeTurns: { "a1|task-2": "turn-5" },
  answers: { "client.releaseThread|c-codex|ext-1": fail("Error", { message: "release refused" }) },
  ops: [
    ensure("a1", "c-codex"),
    { op: "refreshAgentRuntime", agent: "a1" },
    { op: "runtimeRefreshPending", agent: "a1" },
    { op: "$", run: () => (S.activeTurns = {}) },
    { op: "applyPendingRuntimeRefresh", agent: "a1" },
    { op: "runtimeRefreshPending", agent: "a1" },
    { op: "refreshAgentRuntime", agent: "ghost" },
  ],
});
add("runtime-refresh-claude-reload", {
  agents: [{ ...A.claude, sessionSettingResets: ["claude", "codex"] }],
  clients: [C.claude],
  sessions: [session("ps-1", "pub-a2", "claude", "ext-c1"), session("ps-2", "pub-a2", "claude", "ext-c0", "inactive")],
  conv: { bound: [["ext-c1", "a2", "pub-a2"]], loaded: [["ext-c1", "c-claude"]] },
  starting: { a2: [{ delivery: { id: "d-1" } }] },
  answers: { "client.holdsBackgroundWork|c-claude|ext-c1": { $seq: [true, fail("Error", { message: "probe failed" }), false] } },
  ops: [
    { op: "applyPendingRuntimeRefresh", agent: "a2" },
    { op: "applyPendingRuntimeRefresh", agent: "a2", starting: ["d-1"] },
    { op: "applyPendingRuntimeRefresh", agent: "a2", starting: ["d-1"] },
    { op: "holdRuntimeRefresh", agent: "a2", as: "h1" },
    { op: "applyPendingRuntimeRefresh", agent: "a2", starting: ["d-1"] },
    { op: "providerContextBusy", agent: "a2" },
    { op: "releaseRuntimeRefresh", as: "h1" },
    { op: "releaseRuntimeRefresh", as: "h1" },
    { op: "mainRunsBackgroundWork", agent: "a2" },
    { op: "applyPendingRuntimeRefresh", agent: "a2", starting: ["d-1"] },
    { op: "runtimeRefreshPending", agent: "a2" },
  ],
});
add("runtime-refresh-all-now", {
  agents: [A.claude, { ...A.codex, threadId: null }],
  clients: [C.claude, C.codex],
  sessions: [session("ps-1", "pub-a2", "claude", "ext-c1"), session("ps-2", "pub-a2", "codex", "ext-x1")],
  conv: { bound: [["ext-c1", "a2", "pub-a2"], ["ext-x1", "a2", "pub-a2"]], loaded: [["ext-c1", "c-claude"]], unloaded: [["ext-x1", "c-codex"]] },
  blockedDrain: [],
  answers: { "client.holdsBackgroundWork": true },
  ops: [
    { op: "refreshAllAgentRuntimes", timing: "after-background-work" },
    { op: "runtimeRefreshPending", agent: "a2" },
    { op: "refreshAllAgentRuntimes", timing: "now" },
    { op: "runtimeRefreshPending", agent: "a1" },
    { op: "mainRunsBackgroundWork", agent: "a1" },
  ],
});
add("runtime-refresh-blocked", {
  agents: [{ ...A.acp, sessionSettingResets: ["acp:my-agent"] }, { ...A.acp, id: "a9", model: "codex/x", threadId: "pub-a9", sessionSettingResets: ["acp:"] }],
  clients: [C.acp],
  blockedDrain: ["a6"],
  ops: [
    { op: "applyPendingRuntimeRefresh", agent: "a6" },
    { op: "$", run: () => (S.blockedDrain = []) },
    { op: "applyPendingRuntimeRefresh", agent: "a6" },
    { op: "applyPendingRuntimeRefresh", agent: "a9" },
    { op: "runtimeRefreshPending", agent: "a6" },
  ],
});
add("idle-release", {
  agents: [A.codex, A.opencode],
  clients: [C.codex, C.opencode, { ...C.codex, id: "c-codex-2" }],
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1"), session("ps-2", "pub-a4", "opencode", "ext-o1"), session("ps-3", "task-3", "codex", "ext-3")],
  conv: { bound: [["ext-1", "a1", "pub-a1"], ["ext-o1", "a4", "pub-a4"], ["ext-3", "a1", "task-3"], ["ext-r", "a1", "pub-a1"]], loaded: [["ext-1", "c-codex"], ["ext-o1", "c-opencode"], ["ext-3", "c-codex"], ["ext-r", "c-codex"]], routine: [["ext-r", "a1"]], tasks: ["task-3"], executions: ["task-3"], snapshots: [["a1", { threadId: "task-3", activeTurnId: "turn-7" }]] },
  held: ["a4"],
  answers: { "client.holdsBackgroundWork|c-codex|ext-1": { $seq: [fail("Error", { message: "probe failed" }), true, false] } },
  ops: [
    { op: "releaseIdleSession", ext: "ext-1", client: "c-codex-2" },
    { op: "releaseIdleSession", ext: "ext-r", client: "c-codex" },
    { op: "releaseIdleSession", ext: "ext-3", client: "c-codex" },
    { op: "releaseIdleSession", ext: "ext-o1", client: "c-opencode" },
    { op: "$", run: () => (S.held = []) },
    { op: "releaseIdleSession", ext: "ext-o1", client: "c-opencode" },
    { op: "releaseIdleSession", ext: "ext-1", client: "c-codex" },
    { op: "releaseIdleSession", ext: "ext-1", client: "c-codex" },
    { op: "releaseIdleSession", ext: "ext-1", client: "c-codex" },
    { op: "releaseIdleSession", ext: "ext-1", client: "c-codex" },
    { op: "releaseIdleSession", ext: "ext-gone", client: "c-codex" },
  ],
});
add("idle-release-held-states", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1"), session("ps-2", "pub-a1", "claude", "ext-c", "inactive")],
  conv: { bound: [["ext-1", "a1", "pub-a1"], ["ext-x", "a1", "pub-a1"]], loaded: [["ext-1", "c-codex"], ["ext-x", "c-codex"]] },
  starting: { a1: [{ delivery: { id: "d-9" } }] },
  blockedDrain: ["a1"],
  ops: [
    { op: "releaseIdleSession", ext: "ext-x", client: "c-codex" },
    { op: "releaseIdleSession", ext: "ext-1", client: "c-codex" },
    { op: "$", run: () => (S.blockedDrain = []) },
    { op: "releaseIdleSession", ext: "ext-1", client: "c-codex" },
    { op: "$", run: () => (S.starting = {}) },
    { op: "holdRuntimeRefresh", agent: "a1", side: true, as: "h" },
    { op: "releaseIdleSession", ext: "ext-1", client: "c-codex" },
    { op: "mainContextBusy", agent: "a1" },
    { op: "releaseRuntimeRefresh", as: "h" },
    { op: "$", run: () => (S.activeTurns = { "a1|pub-a1": "turn-1" }) },
    { op: "releaseIdleSession", ext: "ext-1", client: "c-codex" },
    { op: "mainContextBusy", agent: "a1" },
  ],
});
add("busy-checks", {
  agents: [A.codex, { ...A.claude, threadId: null }],
  clients: [C.codex, C.claude],
  sessions: [session("ps-1", "pub-a1", "claude", "ext-c1"), session("ps-2", "pub-a1", "codex", "ext-x1"), session("ps-3", "pub-a1", "claude", "ext-c0", "inactive")],
  conv: { bound: [["ext-c1", "a1", "pub-a1"], ["ext-x1", "a1", "pub-a1"], ["ext-t", "a1", "task-1"]], loaded: [["ext-c1", "c-claude"], ["ext-x1", "c-codex"]], tasks: ["task-1"], executions: ["task-1"] },
  heldThreads: { a1: ["ext-t"] },
  answers: { "client.holdsBackgroundWork|c-claude|ext-c1": { $seq: [false, true, fail("Error", { message: "probe failed" })] } },
  ops: [
    { op: "providerContextBusy", agent: "a1" },
    { op: "mainContextBusy", agent: "a1" },
    { op: "mainRunsBackgroundWork", agent: "a1" },
    { op: "mainRunsBackgroundWork", agent: "a1" },
    { op: "mainRunsBackgroundWork", agent: "a1" },
    { op: "mainRunsBackgroundWork", agent: "a2" },
    { op: "providerContextBusy", agent: "a2" },
    { op: "mainContextBusy", agent: "a2" },
    { op: "$", run: () => (S.heldThreads = { a1: ["ext-t", "ext-x1"] }) },
    { op: "mainContextBusy", agent: "a1" },
    { op: "$", run: () => (S.heldThreads = {}) },
    { op: "$", run: () => (S.starting = { a1: [{ delivery: { id: "d" } }] }) },
    { op: "mainContextBusy", agent: "a1" },
    { op: "providerContextBusy", agent: "a1" },
    { op: "holdRuntimeRefresh", agent: "a1", as: "m" },
    { op: "mainContextBusy", agent: "a1" },
  ],
});

// ---- releases, files, compaction loads, archived recovery
add("release-agent-sessions", {
  clients: [C.codex, { ...C.codex, id: "c-codex-2" }, C.opencode],
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1")],
  conv: { bound: [["ext-1", "a1", "pub-a1"], ["ext-2", "a1", "task-2"], ["ext-9", "a2", "pub-a2"]], loaded: [["ext-1", "c-codex"], ["ext-9", "c-codex"]], unloaded: [["ext-2", "c-opencode"]] },
  answers: { "client.releaseThread|c-opencode|ext-2": fail("Error", { message: "release refused" }), "client.archiveThread|c-codex|ext-4": appError("thread not found: ext-4") },
  ops: [{ op: "releaseAgentSessions", agent: "a1", recorded: [["ext-1", "c-codex-2"], ["ext-3", null], ["ext-4", "c-codex"]] }],
});
add("release-agent-sessions-in-use", {
  conv: { bound: [["ext-1", "a1", "pub-a1"]], loaded: [["ext-1", "c-codex"]] },
  answers: { "client.archiveThread|c-codex|ext-1": appError("thread ext-1 already has an active writer"), "client.newestTurnId|c-codex|ext-1": "turn-3" },
  ops: [{ op: "releaseAgentSessions", agent: "a1", recorded: [] }, { op: "releaseAgentSessions", agent: "a1", recorded: [] }],
});
add("release-deleted-session", {
  clients: [C.codex, C.hermes],
  conv: { loaded: [["ext-1", "c-codex"], ["ext-h", "c-hermes"]] },
  answers: { "client.releaseThread|c-codex|ext-1": fail("Error", { message: "release refused" }) },
  ops: [{ op: "releaseDeletedSession", ext: "ext-1" }, { op: "releaseDeletedSession", ext: "ext-h" }, { op: "releaseDeletedSession", ext: "ext-none" }],
});
add("delete-session-files", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1"), session("ps-2", "pub-a1", "codex", "ext-2"), session("ps-3", "task-1", "codex", "ext-2")],
  files: { [P.handoff("ext-1")]: "x", [P.toolset("ext-1")]: "y", [P.steps("ps-1")]: "{}", [P.legacySteps("ext-1")]: "{}", [P.legacySteps("ext-2")]: "{}" },
  fsFail: [{ op: "rm", match: sha("ext-9"), code: "EACCES" }],
  ops: [
    { op: "$save", thread: "ext-1", as: "unused" },
    { op: "deleteProviderSessionFiles", session: "ext-1", databaseSession: "ps-1" },
    { op: "deleteProviderSessionFiles", session: "ext-2", databaseSession: "ps-2" },
    { op: "deleteProviderSessionFiles", session: "ext-2" },
    { op: "deleteProviderSessionFiles", session: "ext-new" },
    { op: "deleteProviderSessionFiles", session: "ext-9" },
  ],
});
add("reconcile-session-files", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1"), session("ps-2", "pub-a1", "codex", "ext-2")],
  files: {
    [P.handoff("ext-1")]: "keep",
    [P.handoff("ext-gone")]: "drop",
    "/obc-user/provider-handoffs/notes.txt": "keep",
    [P.toolset("ext-2")]: "keep",
    [P.toolset("ext-gone")]: "drop",
    [P.legacySteps("ext-gone")]: "drop",
    [P.steps("ps-1")]: "keep",
    [P.steps("ps-gone")]: "drop",
    [P.steps("ext-1")]: "drop",
    [`/obc-user/provider-toolsets/${sha("x").toUpperCase()}`]: "keep",
  },
  dirs: [`/obc-user/provider-work-steps/${sha("dir")}`],
  ops: [{ op: "reconcileProviderSessionFiles" }, { op: "$", run: () => (S.fsFail = [{ op: "readdir", match: "provider-toolsets", code: "EACCES" }]) }, { op: "reconcileProviderSessionFiles" }],
});
add("reconcile-session-files-empty", {
  answers: { "store.database.listProviderSessionIds": fail("Error", { message: "SQLITE_BUSY" }) },
  ops: [{ op: "reconcileProviderSessionFiles" }, { op: "$", run: () => delete S.answers?.["store.database.listProviderSessionIds"] }, { op: "reconcileProviderSessionFiles" }, { op: "$", run: () => (S.answers = { "store.database.listExternalSessionIds": fail("Error", { message: "SQLITE_BUSY" }) }) }, { op: "reconcileProviderSessionFiles" }],
});
add("load-session-for-compaction", {
  agents: [A.codex, A.claude],
  clients: [C.codex, C.claude],
  ops: [
    ensure("a1", "c-codex"),
    { op: "loadSessionForCompaction", agent: "a1", client: "c-codex", ext: "ext-codex-1" },
    { op: "$", run: () => M.loaded.delete("ext-codex-1") },
    { op: "loadSessionForCompaction", agent: "ghost", client: "c-codex", ext: "ext-codex-1" },
    { op: "loadSessionForCompaction", agent: "a1", client: "c-codex", ext: "ext-codex-1" },
    { op: "$", run: () => M.loaded.delete("ext-codex-1") },
    { op: "$", run: () => (S.answers = { "client.request|c-codex|thread/resume": appError("thread not found: ext-codex-1") }) },
    { op: "loadSessionForCompaction", agent: "a1", client: "c-codex", ext: "ext-codex-1" },
    { op: "$", run: () => (S.answers = { "client.request|c-codex|thread/resume": appError("internal error", -32603) }) },
    { op: "loadSessionForCompaction", agent: "a1", client: "c-codex", ext: "ext-codex-1" },
    { op: "loadSessionForCompaction", agent: "a1", client: "c-codex", ext: "ext-unknown" },
    { op: "loadSessionForCompaction", agent: "a2", client: "c-claude", ext: "ext-x" },
  ],
});
add("archived-thread-recovery", {
  agents: [A.codex, A.claude],
  clients: [C.codex, C.claude],
  conv: { bound: [["ext-1", "a1", "pub-a1"]] },
  answers: {
    "client.request|c-codex|turn/start": { $seq: [{ turn: { id: "turn-1", status: "inProgress" } }, appError("thread ext-1 is archived"), { turn: { id: "turn-2" } }, appError("thread ext-1 is archived"), appError("thread ext-1 is archived"), { turn: { id: 5 } }] },
    "client.request|c-codex|thread/resume": { $seq: [appError("thread ext-1 is archived"), { thread: { id: "ext-1" } }] },
    "client.request|c-claude|turn/start": appError("thread ext-1 is archived"),
  },
  ops: [
    { op: "requestWithArchivedThreadRecovery", agent: "a1", client: "c-codex", method: "turn/start", params: { threadId: "ext-1", input: [] } },
    { op: "requestWithArchivedThreadRecovery", agent: "a1", client: "c-codex", method: "turn/start", params: { threadId: "ext-1", input: [] } },
    { op: "requestWithArchivedThreadRecovery", agent: "a1", client: "c-codex", method: "turn/start", params: { input: [] } },
    { op: "requestWithArchivedThreadRecovery", agent: "a1", client: "c-codex", method: "turn/start", params: { threadId: "ext-1" } },
    { op: "requestWithArchivedThreadRecovery", agent: "a2", client: "c-claude", method: "turn/start", params: { threadId: "ext-1" } },
  ],
});

// ---- rotation, refused sessions, work steps, thread context
add("rotate-provider-session", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1"), session("ps-2", "chan-1", "codex", "ext-ch")],
  conv: { bound: [["ext-1", "a1", "pub-a1"], ["ext-ch", "a1", "chan-1"], ["ext-t", "a1", "task-1"]], loaded: [["ext-1", "c-codex"], ["ext-ch", "c-codex"]], channels: [["chan-1", "channel-1"]], tasks: ["task-1"], executions: ["task-1", "chan-1"] },
  history: HISTORY,
  captured: { "ext-1": { t1: "[work steps]\n$ ls\n[end work steps]", t2: "[work steps]\n$ pwd\n[end work steps]" } },
  answers: { "handoffToolSteps.readCapturedSteps|c-codex|ext-ch": fail("TimeoutError", { message: "The session to replace could not be read in time." }) },
  ops: [
    { op: "rotatesSession", agent: "a1", ext: "ext-1" },
    { op: "rotatesSession", agent: "a1", ext: "ext-t" },
    { op: "rotatesSession", agent: "ghost", ext: "ext-1" },
    { op: "rotateProviderSession", agent: "a1", client: "c-codex", ext: "ext-1" },
    { op: "consumePendingHandoff", thread: "ext-codex-1" },
    { op: "rotateProviderSession", agent: "a1", client: "c-codex", ext: "ext-ch" },
    { op: "rotateProviderSession", agent: "a1", client: "c-codex", ext: "ext-t" },
    { op: "rotateProviderSession", agent: "a1", client: "c-codex", ext: "ext-old" },
    { op: "rotateProviderSession", agent: "ghost", client: "c-codex", ext: "ext-1" },
  ],
});
add("rotate-save-fails", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1")],
  conv: { bound: [["ext-1", "a1", "pub-a1"]], loaded: [["ext-1", "c-codex"]] },
  captured: { "ext-1": { t1: "[work steps]\n$ ls\n[end work steps]" } },
  fsFail: [{ op: "mkdir", match: "provider-work-steps", code: "EACCES" }],
  answers: { "compaction.forgetThread": fail("Error", { message: "budget gone" }) },
  ops: [{ op: "rotateProviderSession", agent: "a1", client: "c-codex", ext: "ext-1" }],
});
add("drop-refused-session", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1")],
  conv: { bound: [["ext-1", "a1", "pub-a1"]], loaded: [["ext-1", "c-codex"]] },
  files: { [P.handoff("ext-1")]: "Earlier chat:\nhi" },
  answers: { "client.releaseThread|c-codex|ext-1": fail("Error", { message: "release refused" }) },
  ops: [ensure("a1", "c-codex"), { op: "dropRefusedProviderSession", agent: "a1", ext: "ext-1" }, { op: "consumePendingHandoff", thread: "ext-1" }, { op: "dropRefusedProviderSession", agent: "ghost", ext: "ext-1" }, { op: "retireProviderSession", agent: "a1", ext: "ext-zzz" }],
});
const PS = (id: string, ext: string, provider = "codex") => session(id, "pub-a1", provider, ext);
add("captured-work-steps", {
  sessions: [PS("ps-1", "ext-1"), PS("ps-2", "ext-2"), PS("ps-3", "ext-2"), PS("ps-4", "ext-4"), PS("ps-5", "ext-5"), PS("ps-6", "ext-6"), PS("ps-7", "ext-7")],
  files: {
    [P.steps("ps-1")]: JSON.stringify({ t1: "a", t2: 3, "10": "ten", "2": "two" }),
    [P.legacySteps("ext-2")]: JSON.stringify({ t1: "legacy" }),
    [P.legacySteps("ext-4")]: JSON.stringify({ t1: "legacy four" }),
    [P.steps("ps-5")]: "[1, 2]",
    [P.steps("ps-6")]: "{oops",
  },
  fsFail: [{ op: "readFile", match: sha("ps-7"), code: "EACCES" }],
  ops: [
    { op: "capturedWorkSteps", session: PS("ps-1", "ext-1") },
    { op: "capturedWorkSteps", session: PS("ps-2", "ext-2") },
    { op: "capturedWorkSteps", session: PS("ps-4", "ext-4") },
    { op: "capturedWorkSteps", session: PS("ps-5", "ext-5") },
    { op: "capturedWorkSteps", session: PS("ps-6", "ext-6") },
    { op: "capturedWorkSteps", session: PS("ps-7", "ext-7", "claude") },
    { op: "capturedWorkSteps", session: PS("ps-8", "ext-8") },
  ],
});
// ---- the history handoff of a new session (buildProviderHandoff, also folded in from record-thread-lifecycle.ts)
const handoffOp = (thread = "pub-a1") => ({ op: "buildProviderHandoff", agent: "a1", thread });
const HANDOFF_SESSIONS = [PS("ps-1", "ext-1"), session("ps-2", "pub-a1", "claude", "ext-2", "inactive")];
const HANDOFF_HISTORY = [...HISTORY, row(6, "assistant", "Done.", "ps-9", "t3"), row(7, "assistant", "Checked again.", "ps-1", "t1")];
add("handoff-execution-thread", { conv: { executions: ["exec-1"] }, sessions: HANDOFF_SESSIONS, history: HANDOFF_HISTORY, ops: [handoffOp("exec-1")] });
add("handoff-no-sessions", { history: HANDOFF_HISTORY, ops: [handoffOp()] });
add("handoff-sessions-and-steps", {
  sessions: HANDOFF_SESSIONS,
  history: HANDOFF_HISTORY,
  files: { [P.steps("ps-1")]: JSON.stringify({ t1: "Ran tests; 3 passed." }), [P.steps("ps-2")]: JSON.stringify({ t2: "Edited tests." }) },
  ops: [handoffOp()],
});
add("handoff-capture-unavailable", {
  sessions: HANDOFF_SESSIONS,
  history: HANDOFF_HISTORY,
  files: { [P.steps("ps-2")]: JSON.stringify({ t2: "" }) },
  fsFail: [{ op: "readFile", match: sha("ps-1"), code: "EACCES" }],
  ops: [handoffOp()],
});
add("handoff-earlier-chat", { sessions: HANDOFF_SESSIONS, history: HANDOFF_HISTORY, reset: "m003", ops: [handoffOp()] });
add("handoff-branch", { conv: { tasks: ["task-1"], executions: ["task-1"] }, options: { branchThread: (thread: string) => thread === "task-1" }, history: HANDOFF_HISTORY, ops: [handoffOp("task-1")] });
add("handoff-task-thread-no-branch", { conv: { tasks: ["task-2"], executions: ["task-2"] }, history: HANDOFF_HISTORY, ops: [handoffOp("task-2")] });
add("handoff-imported", { options: { importedHistory: (thread: string) => thread === "pub-a1" }, history: HANDOFF_HISTORY, ops: [handoffOp()] });
add("handoff-empty-history", { sessions: HANDOFF_SESSIONS, history: [], reset: "m000", ops: [handoffOp()] });
add("rotate-unloaded-session", {
  sessions: [session("ps-1", "pub-a1", "codex", "ext-1")],
  conv: { bound: [["ext-1", "a1", "pub-a1"]] },
  ops: [{ op: "rotateProviderSession", agent: "a1", client: "c-codex", ext: "ext-1" }, { op: "consumePendingHandoff", thread: "ext-codex-1" }],
});
add("read-and-save-work-steps", {
  agents: [A.codex, A.claude],
  clients: [C.codex, C.claude],
  conv: { loaded: [["ext-1", "c-codex"], ["ext-c", "c-claude"]] },
  captured: { "ext-1": { t1: "one", "7": "seven" }, "ext-c": {} },
  answers: { "handoffToolSteps.readCapturedSteps|c-claude": fail("Error", { message: "Provider history reader is unavailable." }) },
  ops: [
    { op: "readWorkSteps", session: PS("ps-1", "ext-1") },
    { op: "readWorkSteps", session: PS("ps-1", "ext-1", "claude") },
    { op: "readWorkSteps", session: PS("ps-9", "ext-none") },
    { op: "readWorkSteps", session: PS("ps-2", "ext-c", "claude") },
    { op: "saveWorkSteps", session: PS("ps-1", "ext-1"), captured: '{"t1":"one"}' },
    { op: "$", run: () => (S.fsFail = [{ op: "writeFile", match: "provider-work-steps", code: "ENOSPC" }]) },
    { op: "saveWorkSteps", session: PS("ps-1", "ext-1"), captured: '{"t1":"one"}' },
  ],
});
add("end-thread-context", {
  agents: [A.codex, A.claude],
  clients: [C.codex, C.claude],
  sessions: [session("ps-1", "task-1", "codex", "ext-1"), session("ps-2", "task-1", "claude", "ext-2"), session("ps-3", "task-1", "codex", "ext-0", "inactive"), session("ps-4", "task-2", "claude", "ext-3")],
  conv: { bound: [["ext-1", "a1", "task-1"], ["ext-2", "a1", "task-1"], ["ext-3", "a2", "task-2"]], loaded: [["ext-1", "c-codex"], ["ext-2", "c-claude"], ["ext-3", "c-claude"]], tasks: ["task-1", "task-2"], executions: ["task-1", "task-2"] },
  answers: { "compaction.forgetThread|ext-3": fail("Error", { message: "budget gone" }) },
  ops: [{ op: "endThreadContext", thread: "task-1" }, { op: "endThreadContext", thread: "task-1" }, { op: "endThreadContext", thread: "task-2" }],
});
add("close-routine-archive-in-use", {
  conv: { bound: [["ext-r", "a1", "pub-a1"]], loaded: [["ext-r", "c-codex"]], routine: [["ext-r", "a1"]] },
  answers: { "client.archiveThread|c-codex|ext-r": appError("thread ext-r already has an active writer"), "client.newestTurnId|c-codex|ext-r": fail("Error", { message: "no history" }) },
  ops: [{ op: "closeRoutineThread", ext: "ext-r", archive: true }],
});
add("close-routine-unloaded", {
  clients: [C.codex],
  conv: { bound: [["ext-r", "a1", "pub-a1"]], routine: [["ext-r", "a1"]] },
  answers: { "compaction.forgetThread": fail("Error", { message: "budget gone" }) },
  ops: [{ op: "closeRoutineThread", ext: "ext-r", archive: true }],
});
add("conversation-defects", {
  answers: { "conversation.registerExecutionThread": fail("Error", { message: "registry closed" }), "store.list": { $seq: [[A.codex], fail("Error", { message: "store closed" })] } },
  ops: [ensure("a1", "c-codex", "exec-1"), { op: "rotatesSession", agent: "a1", ext: "ext-1" }, { op: "rotatesSession", agent: "a1", ext: "ext-1" }],
});
add("non-codex-providers-params", {
  agents: [A.antigravity, A.opencode, A.acp, A.grok],
  clients: [C.antigravity, C.opencode, C.acp, C.grok],
  options: { mcpServers: [FILES, NOTION, httpMcp("m-x", "x y"), mcp("m-cu-off", "codebot", { enabled: true })] },
  conv: { bound: [["ext-g", "a5", "pub-a5"], ["ext-o", "a4", "pub-a4"], ["ext-a", "a6", "pub-a6"], ["ext-k", "a3", "pub-a3"]] },
  answers: { "client.catalogAsMcpTools|c-acp": true },
  ops: [
    { op: "threadParams", agent: "a5", client: "c-antigravity", ext: "ext-g" },
    { op: "threadParams", agent: "a4", client: "c-opencode", ext: "ext-o" },
    { op: "threadParams", agent: "a6", client: "c-acp", ext: "ext-a" },
    { op: "resumeThread", agent: "a3", client: "c-grok", ext: "ext-k" },
  ],
});

// ---------------------------------------------------------------- runner
function setup(): void {
  counters.clear();
  fsFailures.clear();
  files = new Map(Object.entries(S.files ?? {}));
  dirs = new Set(["/", "/obc-user", ...(S.dirs ?? [])]);
  for (const path of [...files.keys(), ...(S.dirs ?? [])]) for (let p = parentOf(path); p !== "/"; p = parentOf(p)) dirs.add(p);
  const sessions = structuredClone(S.sessions ?? []);
  M = {
    agents: structuredClone(S.agents),
    sessions,
    sessionAgent: new Map(),
    nextSession: Math.max(0, ...sessions.map((one: any) => Number(String(one.id).slice(3)) || 0)),
    publicThreads: new Map(),
    threadToAgent: new Map(),
    loaded: new Map(),
    unloaded: new Map(),
    routine: new Map(),
    tasks: new Set(S.conv?.tasks ?? []),
    channels: new Map(S.conv?.channels ?? []),
    executions: new Set(S.conv?.executions ?? []),
    snapshots: S.conv?.snapshots ?? [],
    clients: new Map(),
    nextThread: 0,
  };
  for (const def of S.clients) M.clients.set(def.id, makeClient(def));
  for (const one of sessions)
    M.sessionAgent.set(one.id, S.owners?.[one.threadId] ?? M.agents.find((a) => a.threadId === one.threadId)?.id ?? M.agents[0].id);
  for (const [ext, agent, thread] of S.conv?.bound ?? []) {
    M.threadToAgent.set(ext, agent);
    if (thread) M.publicThreads.set(ext, thread);
  }
  for (const [ext, client] of S.conv?.loaded ?? []) M.loaded.set(ext, M.clients.get(client));
  for (const [ext, client] of S.conv?.unloaded ?? []) M.unloaded.set(ext, M.clients.get(client));
  for (const [ext, agent] of S.conv?.routine ?? []) M.routine.set(ext, agent);
}

interface Spec {
  input: Record<string, any>;
  effect?: () => Effect.Effect<any, any>;
  sync?: () => any;
}
const holds = new Map<string, () => void>();
const vars = new Map<string, any>();
const caller = dep("caller");
function spec(lc: any, op: any): Spec {
  const agent = (id: string) => structuredClone(agentOf(id) ?? { id });
  const client = (id: string | null) => (id === null ? null : M.clients.get(id));
  switch (op.op) {
    case "ensureThread": {
      const i = { agent: agent(op.agent), client: client(op.client), executionThreadId: op.execution };
      return { input: i, effect: () => lc.ensureThread(i.agent, i.client, i.executionThreadId) };
    }
    case "startProviderThread": {
      const i = { agent: agent(op.agent), client: client(op.client), publicThreadId: op.thread, reason: op.reason };
      return { input: i, effect: () => lc.startProviderThread(i.agent, i.client, i.publicThreadId, i.reason) };
    }
    case "startRoutineThread": {
      const i = { owner: agent(op.agent), client: client(op.client), routineThreadId: op.thread };
      return { input: i, effect: () => lc.startRoutineThread(i.owner, i.client, i.routineThreadId) };
    }
    case "closeRoutineThread": {
      const i = { externalThreadId: op.ext, archive: op.archive };
      return { input: i, effect: () => lc.closeRoutineThread(i.externalThreadId, i.archive) };
    }
    case "addRoutineDigest": {
      const i = { agent: agent(op.agent), routineName: op.name, answer: op.answer, routineThreadId: op.thread };
      return { input: i, effect: () => lc.addRoutineDigest(i.agent, i.routineName, i.answer, i.routineThreadId) };
    }
    case "threadParams":
    case "resumeThread": {
      const i = { agent: agent(op.agent), client: client(op.client), externalThreadId: op.ext };
      return { input: i, effect: () => lc[op.op](i.agent, i.client, i.externalThreadId) };
    }
    case "loadSessionForCompaction":
    case "rotateProviderSession": {
      const i = { agentId: op.agent, client: client(op.client), externalThreadId: op.ext };
      return { input: i, effect: () => lc[op.op](i.agentId, i.client, i.externalThreadId) };
    }
    case "requestWithArchivedThreadRecovery": {
      const i = { agent: agent(op.agent), client: client(op.client), method: op.method, params: op.params };
      const decoder = op.method === "turn/start" ? decodeTurnResponse : decodeRecordResponse;
      return { input: i, effect: () => lc.requestWithArchivedThreadRecovery(i.agent, i.client, i.method, i.params, decoder) };
    }
    case "deletePendingHandoff": {
      const i = { threadId: op.thread, sent: op.sentVar ? vars.get(op.sentVar) : op.sent };
      return { input: i, effect: () => lc.deletePendingHandoff(i.threadId, i.sent) };
    }
    case "consumePendingHandoff":
      return { input: { threadId: op.thread }, sync: () => lc.consumePendingHandoff(op.thread) };
    case "releaseAgentSessions": {
      const i = { agentId: op.agent, recorded: op.recorded.map(([ext, c]: [string, string | null]) => ({ externalThreadId: ext, client: client(c) })) };
      return { input: i, effect: () => lc.releaseAgentSessions(i.agentId, i.recorded) };
    }
    case "releaseDeletedSession":
      return { input: { externalThreadId: op.ext }, effect: () => lc.releaseDeletedSession(op.ext) };
    case "deleteProviderSessionFiles": {
      const i = { sessionId: op.session, databaseSessionId: op.databaseSession };
      return { input: i, effect: () => lc.deleteProviderSessionFiles(i.sessionId, i.databaseSessionId) };
    }
    case "reconcileProviderSessionFiles":
      return { input: {}, effect: () => lc.reconcileProviderSessionFiles() };
    case "releaseIdleSession": {
      const i = { externalThreadId: op.ext, client: client(op.client) };
      return { input: i, effect: () => lc.releaseIdleSession(i.externalThreadId, i.client, caller.held) };
    }
    case "applyPendingRuntimeRefresh": {
      const i = { agent: agent(op.agent), startingDeliveryIds: op.starting };
      return { input: i, effect: () => lc.applyPendingRuntimeRefresh(i.agent, i.startingDeliveryIds ? new Set(i.startingDeliveryIds) : undefined) };
    }
    case "refreshAgentRuntime":
      return { input: { agentId: op.agent }, effect: () => lc.refreshAgentRuntime(op.agent) };
    case "refreshAllAgentRuntimes":
      return { input: { timing: op.timing }, effect: () => lc.refreshAllAgentRuntimes(op.timing) };
    case "runtimeRefreshPending":
      return { input: { agentId: op.agent }, sync: () => lc.runtimeRefreshPending(op.agent) };
    case "holdRuntimeRefresh": {
      const i = { agentId: op.agent, sideThread: op.side, handle: op.as };
      return {
        input: i,
        sync: () => {
          holds.set(op.as, lc.holdRuntimeRefresh(i.agentId, i.sideThread));
          return null;
        },
      };
    }
    case "releaseRuntimeRefresh":
      return { input: { handle: op.as }, sync: () => holds.get(op.as)?.() };
    case "mainRunsBackgroundWork": {
      const i = { agent: agent(op.agent) };
      return { input: i, effect: () => lc.mainRunsBackgroundWork(i.agent) };
    }
    case "providerContextBusy":
    case "mainContextBusy":
    case "approvalPolicy": {
      const i = { agent: agent(op.agent) };
      return { input: i, sync: () => lc[op.op](i.agent) };
    }
    case "endThreadContext":
      return { input: { threadId: op.thread }, effect: () => lc.endThreadContext(op.thread) };
    case "dropRefusedProviderSession":
      return { input: { agentId: op.agent, externalThreadId: op.ext }, effect: () => lc.dropRefusedProviderSession(op.agent, op.ext) };
    case "rotatesSession":
      return { input: { agentId: op.agent, externalThreadId: op.ext }, sync: () => lc.rotatesSession(op.agent, op.ext) };
    case "retireProviderSession": {
      const i = { agent: agent(op.agent), externalThreadId: op.ext };
      return { input: i, sync: () => lc.retireProviderSession(i.agent, i.externalThreadId) };
    }
    case "buildProviderHandoff":
      return { input: { agentId: op.agent, threadId: op.thread }, effect: () => lc.buildProviderHandoff(op.agent, op.thread) };
    case "capturedWorkSteps":
    case "readWorkSteps":
      return { input: { session: op.session }, effect: () => lc[op.op](structuredClone(op.session)) };
    case "saveWorkSteps":
      return { input: { session: op.session, captured: op.captured }, effect: () => lc.saveWorkSteps(structuredClone(op.session), op.captured) };
    case "logRecovery":
      return { input: { agentId: op.agent, provider: op.provider, outcome: op.outcome }, sync: () => lc.logRecovery(op.agent, op.provider, op.outcome) };
    case "dispose":
      return { input: {}, sync: () => lc.dispose() };
    default:
      throw new Error(`unknown op ${op.op}`);
  }
}

const recorded: any[] = [];
let opCount = 0;
let callCount = 0;
for (const scenario of scenarios) {
  S = scenario;
  setup();
  log = [];
  const lc = build();
  S.prepare?.(lc);
  if (log.length > 0) throw new Error(`${S.name}: the preparation called a port`);
  holds.clear();
  vars.clear();
  const ops: any[] = [];
  for (const op of S.ops) {
    if (op.op === "$") {
      op.run();
      continue;
    }
    const kind = op.op === "$save" ? "consumePendingHandoff" : op.op;
    const one = spec(lc, { ...op, op: kind });
    const entry: any = { op: kind, in: blobify(plain(one.input, true)) };
    log = [];
    if (one.effect) {
      const exit: any = await Effect.runPromiseExit(one.effect());
      if (exit._tag === "Success") entry.result = blobify(plain(exit.value, true));
      else {
        const failed = Cause.findError(exit.cause);
        if (Result.isSuccess(failed)) entry.error = errorText(unwrap(failed.success));
        else {
          const defect = Cause.findDefect(exit.cause);
          entry.error = errorText(unwrap(Result.isSuccess(defect) ? defect.success : Cause.squash(exit.cause)));
          entry.defect = true;
        }
      }
    } else {
      try {
        entry.result = blobify(plain(one.sync?.(), true));
      } catch (error) {
        entry.error = errorText(unwrap(error));
        entry.defect = true;
      }
    }
    entry.calls = log;
    if (op.op === "$save") vars.set(op.as, lc.consumePendingHandoff(op.thread));
    if (entry.error?.includes("unmodeled")) console.warn(`${S.name} ${kind}: ${entry.error}`);
    opCount++;
    callCount += log.length;
    ops.push(entry);
  }
  const config = S.config ?? {};
  recorded.push({
    name: S.name,
    config: { serverHost: config.serverHost ?? false, agentCursorDrawn: config.agentCursorDrawn ?? false, computerUseOnWayland: config.computerUseOnWayland ?? false, computerUseForegroundInput: config.computerUseForegroundInput ?? false },
    ops,
  });
}
const fixture = {
  config: { userDataPath: "/obc-user", sharedRoot: "/codebot/Shared", automationRoot: "/codebot/automation", platform: process.platform, codexDirectOnlyNamespaces: CODEX_DIRECT_ONLY_NAMESPACES },
  blobs,
  scenarios: recorded,
};
writeFileSync(join(out, "thread-start.json"), `${JSON.stringify(fixture, null, 1)}\n`);
console.log(`thread-start.json: ${recorded.length} scenarios, ${opCount} operations, ${callCount} calls, ${blobs.length} blobs`);
process.exit(0);
