// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the agent host double stands in for the app's AgentService.
// The project rules decided in Rust (CODEBOT_RUST_WORKFLOWS, `workflows:projectService.*` on the real
// `workflows-probe`) against the TypeScript rules: the same script of project actions runs on a real database and real
// folders once with each, and the answers, refusals, agent-service calls and events must match.
import { existsSync } from "node:fs";
import { mkdir, mkdtemp, realpath, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { AgentSummary } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { afterEach, describe, expect, it } from "vitest";
import { isProtectedFolder } from "../../main/agent-folders";
import { RustWorkflowsClient, resolveWorkflowsProbeBinary, type WorkflowsRpc } from "../../main/rust-bridge/workflows";
import { CodeBotDatabase } from "../codebot-database";
import { runCauseEffect } from "../effect-boundary";
import { ProjectService, type ProjectServiceOptions } from "./project-service";

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0)) await cleanup();
});

interface Folders {
  root: string;
  main: string;
  inner: string;
  extra: string;
  extraSub: string;
  outside: string;
  outsideSub: string;
  missing: string;
  inData: string;
}

async function folders(): Promise<Folders> {
  // The real path: both rule sets answer with real paths (macOS puts the temp folder behind /var -> /private/var).
  const root = await realpath(await mkdtemp(join(tmpdir(), "project-rules-")));
  const paths: Folders = {
    root,
    main: join(root, "work", "main"),
    inner: join(root, "work", "main", "inner"),
    extra: join(root, "work", "extra"),
    extraSub: join(root, "work", "extra", "sub"),
    outside: join(root, "outside"),
    outsideSub: join(root, "outside", "sub"),
    missing: join(root, "missing"),
    inData: join(root, "data", "inside"),
  };
  for (const path of [paths.inner, paths.extraSub, paths.outsideSub, paths.inData])
    await mkdir(path, { recursive: true });
  return paths;
}

/** The agent service as the project service sees it: agents in memory, every call written down. */
function agentHost(root: string) {
  const agents: AgentSummary[] = [];
  const calls: unknown[] = [];
  let next = 0;
  const make = async (input: { name: string; projectId?: string; provider?: string; model?: string }) => {
    next += 1;
    const workspacePath = join(root, "agents", `agent-${next}`);
    await mkdir(workspacePath, { recursive: true });
    const agent = {
      id: `agent-${next}`,
      name: input.name,
      title: "",
      provider: input.provider ?? "codex",
      model: input.model ?? "model-1",
      reasoningEffort: "medium",
      workspacePath,
      avatarSeed: "seed",
      avatarHue: null,
      avatarColor: null,
      ...(input.projectId === undefined ? {} : { projectId: input.projectId }),
    } as unknown as AgentSummary;
    agents.push(agent);
    return agent;
  };
  const host = {
    sharedRoot: join(root, "codebot", "shared"),
    listAgents: () => [...agents],
    createProjectAgent: (input: { projectId: string; name: string; role: string; provider?: string; model?: string }) =>
      Effect.promise(async () => {
        calls.push({ call: "createProjectAgent", name: input.name, role: input.role, model: input.model ?? null });
        const agent = await make(input);
        Object.assign(agent, { title: input.role });
        return agent;
      }),
    updateAgent: (input: { agentId: string; access?: string; name?: string }) =>
      Effect.sync(() => {
        calls.push({ call: "updateAgent", ...input });
        return agents.find((agent) => agent.id === input.agentId);
      }),
    deleteAgent: (agentId: string) =>
      Effect.sync(() => {
        calls.push({ call: "deleteAgent", agentId });
        agents.splice(
          agents.findIndex((agent) => agent.id === agentId),
          1,
        );
      }),
    agentProjectChanged: (agentIds: readonly string[]) => calls.push({ call: "agentProjectChanged", agentIds }),
    startTask: () => Effect.die("not used"),
    listTasks: () => ({ tasks: [] }),
    closeTask: () => Effect.void,
    reopenTask: () => Effect.void,
    taskReadStates: () => new Map(),
    attentionThreadIds: () => new Set<string>(),
    on: () => {},
    off: () => {},
    setProjectProvidersOn: () => Effect.void,
    providerGloballyOn: () => true,
  };
  return { host: host as unknown as ProjectServiceOptions["agents"], calls, make };
}

/**
 * Ids and clocks differ between two runs: the JSON text of a value with the projects named by their order, and only
 * whether a time is set.
 */
function normalized(value: unknown, projectIds: string[]): string {
  return JSON.stringify(value ?? null, (key, item) => {
    if (key === "createdAt" || key === "updatedAt" || key === "archivedAt") return item === null ? null : "set";
    if (typeof item === "string" && item.startsWith("project-")) {
      if (!projectIds.includes(item)) projectIds.push(item);
      return `P${projectIds.indexOf(item) + 1}`;
    }
    return item;
  });
}

/** What a script run gave, as JSON with the temp folder written `<root>`. */
interface ScriptOutcome {
  log: Array<{ label: string; value?: string; error?: string }>;
  calls: string;
  events: string;
  rustCalls: string[];
}

async function runScript(rules: WorkflowsRpc | null, rustCalls?: string[]): Promise<ScriptOutcome> {
  const paths = await folders();
  const database = new CodeBotDatabase(join(paths.root, "data"));
  await runCauseEffect(database.initialize());
  const { host, calls, make } = agentHost(paths.root);
  const agentFolders = host as unknown as { sharedRoot: string };
  const service = new ProjectService({
    database,
    agents: host,
    readerId: () => null,
    // The app's rule (application-services.ts), on the same disk the Rust rules get.
    isProtectedFolder: (path) => isProtectedFolder(path, [], agentFolders.sharedRoot, database.userDataPath),
    rustRules: rules,
  });
  cleanups.push(async () => {
    service.stop();
    database.close();
    await rm(paths.root, { recursive: true, force: true });
  });
  const events: unknown[] = [];
  service.subscribe((event) => {
    if (event.type !== "activity-changed") events.push(event);
  });
  const log: ScriptOutcome["log"] = [];
  const projectIds: string[] = [];
  const step = async (label: string, work: () => Effect.Effect<unknown, unknown>) => {
    try {
      log.push({ label, value: normalized(await Effect.runPromise(work()), projectIds) });
    } catch (error) {
      log.push({ label, error: messageOf(error) });
    }
  };

  await step("check main", () => service.checkFolder(paths.main));
  await step("check missing", () => service.checkFolder(paths.missing));
  await step("check app data", () => service.checkFolder(paths.inData));
  await step("create without a name", () => service.create({ name: "  ", mainFolder: paths.main }, null));
  await step("create in app data", () => service.create({ name: "X", mainFolder: paths.inData }, null));
  await step("create in a missing folder", () => service.create({ name: "X", mainFolder: paths.missing }, null));
  await step("create Alpha", () =>
    service.create(
      {
        name: "  Alpha ",
        mainFolder: paths.main,
        additionalFolders: [paths.extraSub, paths.extra, paths.inner, paths.missing, paths.inData],
        accessLevel: "open",
        replyRule: "   ",
        instructions: "Be brief.",
        agents: [
          { name: " Ann ", role: " lead ", instructions: "Plan first." },
          { name: "Bob", role: "", runtime: { provider: "codex", model: "model-2", reasoningEffort: "high" } },
        ],
      },
      "owner-1",
    ),
  );
  const alpha = service.list().find((project) => project.name === "Alpha");
  if (!alpha) throw new Error("Alpha was not created.");
  const [ann, bob] = alpha.agentIds;
  if (!ann || !bob) throw new Error("Alpha has no agents.");
  await step("update with an empty name", () => service.update({ projectId: alpha.id, name: " " }));
  await step("update", () =>
    service.update({
      projectId: alpha.id,
      name: " Beta ",
      accessLevel: "normal",
      replyRule: "Reply short.",
      mainFolder: paths.extra,
    }),
  );
  await step("update back", () => service.update({ projectId: alpha.id, mainFolder: paths.main }));
  await step("add outside", () => service.addFolder({ projectId: alpha.id, path: paths.outside }));
  await step("add inside outside", () => service.addFolder({ projectId: alpha.id, path: paths.outsideSub }));
  await step("add missing", () => service.addFolder({ projectId: alpha.id, path: paths.missing }));
  await step("add app data", () => service.addFolder({ projectId: alpha.id, path: paths.inData }));
  await step("add the parent of main", () =>
    service.addFolder({ projectId: alpha.id, path: join(paths.root, "work") }),
  );
  await step("remove main", () => service.removeFolder({ projectId: alpha.id, path: paths.main }));
  await step("remove unlisted", () => service.removeFolder({ projectId: alpha.id, path: paths.missing }));
  await step("workspace outside", () =>
    service.setAgentWorkspace({ projectId: alpha.id, agentId: ann, path: join(paths.root, "agents") }),
  );
  await step("workspace inner", () =>
    service.setAgentWorkspace({ projectId: alpha.id, agentId: ann, path: paths.inner }),
  );
  await step("workspace main", () =>
    service.setAgentWorkspace({ projectId: alpha.id, agentId: bob, path: paths.main }),
  );
  await step("workspace missing", () =>
    service.setAgentWorkspace({ projectId: alpha.id, agentId: ann, path: paths.missing }),
  );
  await step("remove outside", () => service.removeFolder({ projectId: alpha.id, path: paths.outside }));
  await step("create an agent without a name", () => service.createAgent({ projectId: alpha.id, name: " ", role: "" }));
  await step("create Cy", () => service.createAgent({ projectId: alpha.id, name: " Cy ", role: " helper " }));
  await step("create Gamma", () => service.create({ name: "Gamma", mainFolder: paths.outside }, null));
  const gamma = service.list().find((project) => project.name === "Gamma");
  const lone = gamma?.agentIds[0];
  if (!gamma || !lone) throw new Error("Gamma was not created.");
  await step("move the only agent of Gamma", () => service.addAgent({ projectId: alpha.id, agentId: lone }));
  const free = await make({ name: "Dee" });
  await step("move a free agent", () => service.addAgent({ projectId: alpha.id, agentId: free.id }));
  await step("move it again", () => service.addAgent({ projectId: alpha.id, agentId: free.id }));
  await step("move Bob to Gamma", () => service.addAgent({ projectId: gamma.id, agentId: bob }));
  await step("remove Bob from Gamma", () => service.removeAgent({ projectId: gamma.id, agentId: bob }));
  const cy = service.find(alpha.id)?.agentIds.find((id) => id !== ann && id !== free.id);
  if (!cy) throw new Error("Cy is missing.");
  await step("remove Cy", () => service.removeAgent({ projectId: alpha.id, agentId: cy }));
  await step("remove Dee", () => service.removeAgent({ projectId: alpha.id, agentId: free.id }));
  await step("remove a stranger", () => service.removeAgent({ projectId: alpha.id, agentId: "agent-404" }));
  await step("archive", () => service.archive(alpha.id));
  await step("archive again", () => service.archive(alpha.id));
  await step("update archived", () => service.update({ projectId: alpha.id, name: "Z" }));
  await step("add a folder to an archived project", () =>
    service.addFolder({ projectId: alpha.id, path: paths.outside }),
  );
  await step("restore", () => service.restore(alpha.id));
  await step("restore again", () => service.restore(alpha.id));
  await step("delete", () => service.delete(alpha.id));
  await step("delete Gamma", () => service.delete(gamma.id));
  const root = (text: string) => text.replaceAll(paths.root, "<root>");
  return {
    log: log.map((entry) => ({
      ...entry,
      ...(entry.value === undefined ? {} : { value: root(entry.value) }),
    })),
    calls: root(JSON.stringify(calls)),
    events: root(normalized(events, projectIds)),
    rustCalls: rustCalls ?? [],
  };
}

/** The text of a refusal: `ProjectFailed` keeps the error in `cause`. */
function messageOf(error: unknown): string {
  if (typeof error === "object" && error !== null && "cause" in error && error.cause instanceof Error)
    return error.cause.message;
  return error instanceof Error ? error.message : String(error);
}

function recorded(client: WorkflowsRpc) {
  const methods: string[] = [];
  const rpc: WorkflowsRpc = {
    request: (method, params) => {
      methods.push(method);
      return client.request(method, params);
    },
  };
  return { rpc, methods };
}

describe("the project rules without Rust", () => {
  it("run the TypeScript rules when the Rust call fails, with the same result", async () => {
    const reference = await runScript(null);
    let tries = 0;
    const broken: WorkflowsRpc = {
      request: () => {
        tries += 1;
        return Promise.reject(new Error("The Rust core is not running."));
      },
    };
    const fallback = await runScript(broken);
    expect(tries).toBeGreaterThan(20);
    expect(fallback).toEqual(reference);
    expect(reference.log).toContainEqual({ label: "create without a name", error: "Give the project a name." });
  });
});

const probe = resolveWorkflowsProbeBinary();
describe.skipIf(!existsSync(probe))("the project rules in Rust (workflows-probe)", () => {
  it("answer every action like the TypeScript rules", async () => {
    const reference = await runScript(null);
    const client = new RustWorkflowsClient(probe);
    try {
      const { rpc, methods } = recorded(client);
      const planned = await runScript(rpc, methods);
      expect({ ...planned, rustCalls: [] }).toEqual(reference);
      for (const method of [
        "checkFolder",
        "planCreate",
        "planCreateAgent",
        "planUpdate",
        "planArchive",
        "planDelete",
        "planFolder",
        "planWorkspace",
        "planRemoveAgent",
        "planAddAgent",
      ])
        expect(methods).toContain(`workflows:projectService.${method}`);
    } finally {
      client.stop();
    }
  });
});
