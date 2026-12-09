// The Rust plan of a workflow pass (CODEBOT_RUST_WORKFLOWS) against the TypeScript pass: the same workflow, with
// answer fields, `{{templates}}` and checks, runs once with the TypeScript engine and once with `workflows:engine.plan`
// (the real `workflows-probe` binary), on real SQLite stores. The step rows, notices, hand-offs and run ends must match.
import { existsSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type {
  WorkflowEdge,
  WorkflowFields,
  WorkflowGraph,
  WorkflowNode,
  WorkflowNodeKind,
  WorkflowStepSource,
} from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { afterEach, describe, expect, it } from "vitest";
import {
  RustWorkflowsClient,
  resolveWorkflowsProbeBinary,
  useRustWorkflows,
  type WorkflowsRpc,
} from "../../main/rust-bridge/workflows";
import { CodeBotDatabase } from "../codebot-database";
import { runCauseEffect } from "../effect-boundary";
import { WorkflowGitHubStore } from "./workflow-github-store";
import { WorkflowRunStore } from "./workflow-run-store";
import { WorkflowStore } from "./workflow-store";
import { createWorkflows, type WorkflowNotice, type WorkflowRunEnd } from "./workflows";

const at = { x: 0, y: 0 };
const node = (id: string, kind: WorkflowNodeKind, fields: WorkflowFields): WorkflowNode => ({ id, kind, at, fields });
const edge = (id: string, from: string, to: string, branch?: "yes" | "no"): WorkflowEdge => ({
  id,
  from,
  to,
  type: "text",
  ...(branch ? { branch } : {}),
});

const GRAPH: WorkflowGraph = {
  nodes: [
    node("t", "trigger", { trigger: "manual" }),
    node("p", "prompt", { text: "Ticket: the customer wants a refund for order 7." }),
    node("m", "llm", {
      prompt: "Read the ticket.",
      answer: "title: text; count: integer; tags?: list; priority: high|normal|low",
    }),
    node("j", "llm", { system: "You are {{ priority }}.", prompt: "Use {{count}} items: {{tags}}" }),
    node("a", "agent", {
      agentId: "agent-1",
      task: "Handle {{title}} ({{priority}}) x{{count}}",
      answer: "summary: text; done: yes/no",
    }),
    node("c", "condition", { check: "done and priority = high and count >= 2" }),
    node("bad", "condition", { check: "count >" }),
    node("yes", "output", { target: "notify", title: "Done: {{title}}", message: "{{summary}} [{{tags}}]" }),
    node("no", "output", { target: "notify" }),
    node("plain", "output", { target: "notify" }),
    node("q", "approval", { question: "Send {{title}} with {{tags}}?" }),
    node("fin", "output", { target: "notify", title: "Final {{title}}" }),
  ],
  edges: [
    edge("e1", "t", "m"),
    edge("e2", "p", "m"),
    edge("e3", "m", "j"),
    edge("e4", "m", "a"),
    edge("e5", "a", "c"),
    edge("e6", "m", "c"),
    edge("e7", "m", "bad"),
    edge("e8", "c", "yes", "yes"),
    edge("e9", "c", "no", "no"),
    edge("e10", "a", "plain"),
    edge("e11", "c", "q", "yes"),
    edge("e12", "q", "fin"),
  ],
  strokes: [],
};

const LLM_ANSWER = 'Sure.\n{"title": "Refund order 7", "count": 2, "tags": ["billing", "urgent"], "priority": "High"}';
const AGENT_ANSWER = 'Done.\n{"summary": "Refunded the order", "done": "yes"}';

interface StepRow {
  nodeId: string;
  kind: WorkflowNodeKind;
  attempt: number;
  agentId: string | null;
  status: string;
  input: string;
  output: string | null;
  branch: string | null;
  error: string | null;
  settings: WorkflowFields | null;
  /** `stepId` is the node of the source step (ids differ between stores). */
  sources: WorkflowStepSource[] | undefined;
}

interface Outcome {
  steps: StepRow[];
  notices: Array<Omit<WorkflowNotice, "workflowId">>;
  handoffs: string[];
  prompts: string[];
  ends: Array<Omit<WorkflowRunEnd, "endedAt" | "startedAt" | "runId">>;
  status: string;
}

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0)) await cleanup();
  useRustWorkflows(null);
});

async function waitFor(check: () => boolean, label: string): Promise<void> {
  const deadline = Date.now() + 10_000;
  while (!check()) {
    if (Date.now() > deadline) throw new Error(`Timed out waiting for ${label}.`);
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
}

async function runScenario(planner: WorkflowsRpc | null | undefined): Promise<Outcome> {
  const root = await mkdtemp(join(tmpdir(), "workflow-rust-plan-"));
  const database = new CodeBotDatabase(root);
  await runCauseEffect(database.initialize());
  const store = new WorkflowStore({ database });
  const runs = new WorkflowRunStore({ database });
  const notices: WorkflowNotice[] = [];
  const handoffs: string[] = [];
  const prompts: string[] = [];
  const ends: WorkflowRunEnd[] = [];
  const turns = new Map<string, string>();
  let deliveries = 0;
  const workflows = await Effect.runPromise(
    createWorkflows({
      store,
      runs,
      github: new WorkflowGitHubStore({ database }),
      githubApp: () => null,
      delivery: (deliveryId) => ({ status: "completed", turnId: `turn-${deliveryId}`, error: null }),
      turnAnswer: (_agentId, turnId) => turns.get(turnId) ?? null,
      sendHandoff: (input) =>
        Effect.sync(() => {
          deliveries += 1;
          const deliveryId = `delivery-${deliveries}`;
          turns.set(`turn-${deliveryId}`, AGENT_ANSWER);
          handoffs.push(input.text);
          return deliveryId;
        }),
      stopDelivery: () => Effect.void,
      generateText: (request) =>
        Effect.sync(() => {
          prompts.push(request.prompt);
          return request.outputSchema ? LLM_ANSWER : "A plain reply.";
        }),
      notify: (notice) => notices.push(notice),
      connectionOn: () => false,
      post: () => Effect.succeed({ posted: true as const }),
      changed: () => {},
      rearm: () => {},
      timezone: () => "UTC",
      runEnded: (end) => ends.push(end),
      ...(planner === undefined ? {} : { rustPlanner: planner }),
    }),
  );
  cleanups.push(async () => {
    await Effect.runPromise(workflows.close());
    database.close();
    await rm(root, { recursive: true, force: true });
  });
  const detail = await Effect.runPromise(workflows.create({ title: "Refunds", graph: GRAPH }));
  const started = await Effect.runPromise(
    workflows.startRun({ workflowId: detail.summary.id, requestId: "request-1" }),
  );
  const runId = started.run.id;
  const step = (nodeId: string) => runs.steps(runId).find((candidate) => candidate.nodeId === nodeId);
  await waitFor(() => {
    void Effect.runPromise(workflows.sweep());
    return step("q")?.status === "approval" && runs.run(runId)?.status === "approval";
  }, "the approval step");
  const approval = step("q");
  if (!approval) throw new Error("No approval step.");
  await Effect.runPromise(workflows.decide({ stepId: approval.id, approved: true }));
  await waitFor(() => ends.length > 0, "the end of the run");
  const ids = new Map(runs.steps(runId).map((row) => [row.id, row.nodeId]));
  return {
    steps: runs
      .steps(runId)
      .map((row) => ({
        nodeId: row.nodeId,
        kind: row.kind,
        attempt: row.attempt,
        agentId: row.agentId,
        status: row.status,
        input: row.input,
        output: row.output,
        branch: row.branch,
        error: row.error,
        settings: row.settings,
        sources: row.sources?.map((source) => ({
          ...source,
          stepId: source.stepId ? (ids.get(source.stepId) ?? `unknown ${source.stepId}`) : null,
        })),
      }))
      .sort((left, right) => left.nodeId.localeCompare(right.nodeId)),
    notices: notices.map(({ workflowId: _id, ...notice }) => notice),
    handoffs,
    prompts: [...prompts].sort(),
    ends: ends.map(({ status, source, stepKinds }) => ({ status, source, stepKinds: [...stepKinds].sort() })),
    status: runs.run(runId)?.status ?? "missing",
  };
}

/** Counts the plans and records whether any was declined. */
function counted(client: WorkflowsRpc) {
  const seen = { plans: 0, declined: 0 };
  const rpc: WorkflowsRpc = {
    request: async (method, params) => {
      const reply = await client.request(method, params);
      if (method === "workflows:engine.plan") {
        seen.plans += 1;
        if (typeof reply === "object" && reply !== null && "declined" in reply && reply.declined !== null)
          seen.declined += 1;
      }
      return reply;
    },
  };
  return { rpc, seen };
}

describe("the TypeScript pass (reference)", () => {
  it("runs the answer, template and check workflow to its end", async () => {
    const outcome = await runScenario(null);
    expect(outcome.status).toBe("failed");
    const byNode = new Map(outcome.steps.map((step) => [step.nodeId, step]));
    expect(byNode.get("c")).toMatchObject({ status: "done", branch: "yes" });
    expect(byNode.get("no")).toMatchObject({ status: "skipped" });
    expect(byNode.get("bad")).toMatchObject({
      status: "failed",
      error: "The check of this step is not valid. Correct it, then run the step again.",
    });
    expect(outcome.handoffs[0]).toContain('Handle "Refund order 7" (high) x2');
    expect(outcome.notices).toContainEqual({
      kind: "approval",
      workflowTitle: "Refunds",
      text: "Send Refund order 7 with billing, urgent?",
    });
  });
});

describe("the planner fallback", () => {
  it("runs the TypeScript pass when the planner fails, with the same result", async () => {
    const reference = await runScenario(null);
    let calls = 0;
    const broken: WorkflowsRpc = {
      request: () => {
        calls += 1;
        return Promise.reject(new Error("The Rust core is not running."));
      },
    };
    const fallback = await runScenario(broken);
    expect(calls).toBeGreaterThan(0);
    expect(fallback).toEqual(reference);
  });

  it("is off unless CODEBOT_RUST_WORKFLOWS is on, even with a registered connection", async () => {
    let calls = 0;
    useRustWorkflows({
      request: () => {
        calls += 1;
        return Promise.reject(new Error("not used"));
      },
    });
    const previous = process.env.CODEBOT_RUST_WORKFLOWS;
    delete process.env.CODEBOT_RUST_WORKFLOWS;
    try {
      await runScenario(undefined);
    } finally {
      if (previous !== undefined) process.env.CODEBOT_RUST_WORKFLOWS = previous;
    }
    expect(calls).toBe(0);
  });
});

const probe = resolveWorkflowsProbeBinary();
describe.skipIf(!existsSync(probe))("the Rust plan with the real workflows-probe", () => {
  it("gives the same steps, notices, hand-offs and run end as the TypeScript pass", async () => {
    const reference = await runScenario(null);
    const client = new RustWorkflowsClient(probe);
    try {
      const { rpc, seen } = counted(client);
      const planned = await runScenario(rpc);
      expect(seen.plans).toBeGreaterThan(3);
      expect(seen.declined).toBe(0);
      expect(planned).toEqual(reference);
    } finally {
      client.stop();
    }
  });

  it("is used through the shared connection when CODEBOT_RUST_WORKFLOWS is on", async () => {
    const reference = await runScenario(null);
    const client = new RustWorkflowsClient(probe);
    const previous = process.env.CODEBOT_RUST_WORKFLOWS;
    process.env.CODEBOT_RUST_WORKFLOWS = "1";
    try {
      const { rpc, seen } = counted(client);
      useRustWorkflows(rpc);
      const planned = await runScenario(undefined);
      expect(seen.plans).toBeGreaterThan(3);
      expect(planned).toEqual(reference);
    } finally {
      if (previous === undefined) delete process.env.CODEBOT_RUST_WORKFLOWS;
      else process.env.CODEBOT_RUST_WORKFLOWS = previous;
      client.stop();
    }
  });
});
