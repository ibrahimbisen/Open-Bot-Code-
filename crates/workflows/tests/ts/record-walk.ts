// Records the workflow graph walk (src/backend/workflows/workflow-walk.ts, workflowLoopEdges) into tests/fixtures/walk.json.
// Run: bun crates/workflows/tests/ts/record-walk.ts   Calls the REAL TypeScript functions on seeded random graphs.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { workflowLoopEdges } from "../../../../packages/contracts/src/ipc-workflows";
import {
  agentFileInputs,
  agentHandoffText,
  agentStepText,
  conditionAnswer,
  conditionPrompt,
  currentAnswers,
  endedWithoutAnswer,
  inputText,
  mediaAccount,
  mediaImages,
  mediaInputs,
  mediaInputText,
  mediaStepPrompt,
  mediaVoice,
  modelStepPrompt,
  nextActions,
  runScope,
  soloInputs,
  stepRecord,
  unsupportedNode,
} from "../../../../src/backend/workflows/workflow-walk";

type Case = { name: string; method: string; params: unknown; outcome: { result: unknown } | { error: { message: string } } };
const out = join(import.meta.dirname, "..", "fixtures");
mkdirSync(out, { recursive: true });
const cases: Case[] = [];
function record(name: string, method: string, params: unknown, run: () => unknown): void {
  try {
    cases.push({ name, method, params, outcome: { result: run() ?? null } });
  } catch (e) {
    cases.push({ name, method, params, outcome: { error: { message: (e as Error).message } } });
  }
}
// biome-ignore lint: recorder
type Any = any;
let seed = 12345;
const rnd = () => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return seed / 2 ** 32;
};
const pick = <T,>(list: readonly T[]): T => list[Math.floor(rnd() * list.length)] as T;

const KINDS = ["trigger", "prompt", "llm", "agent", "condition", "image", "asset", "output", "approval", "text", "note"];
function randomGraph(): Any {
  const n = 3 + Math.floor(rnd() * 6);
  const placed = rnd() < 0.6;
  const nodes = Array.from({ length: n }, (_, i) => {
    const kind = i === 0 && rnd() < 0.7 ? "trigger" : pick(KINDS);
    const fields: Any = {};
    if (kind === "asset" && rnd() < 0.7) fields.fileId = `file-${i}`;
    if (kind === "llm" && rnd() < 0.5) fields.prompt = pick(["a", "b", ""]);
    if (kind === "trigger") fields.trigger = pick(["manual", "schedule", "message"]);
    return { id: `n${i}`, kind, fields, ...(placed ? { at: { x: Math.floor(rnd() * 3) * 100, y: Math.floor(rnd() * 3) * 100 } } : {}) };
  });
  const edges: Any[] = [];
  const m = Math.floor(rnd() * (n + 3));
  for (let i = 0; i < m; i++) {
    const from = nodes[Math.floor(rnd() * n)] as Any;
    const to = nodes[Math.floor(rnd() * n)] as Any;
    const type = from.kind === "image" || from.kind === "asset" ? pick(["text", "image", "file"]) : "text";
    const edge: Any = { id: `e${i}`, from: from.id, to: to.id, type };
    if (from.kind === "condition" && rnd() < 0.85) edge.branch = pick(["yes", "no"]);
    edges.push(edge);
  }
  return { nodes, edges, strokes: [] };
}
function randomSteps(graph: Any): Any[] {
  let sequence = 1;
  const steps: Any[] = [];
  for (const node of [...graph.nodes].sort(() => rnd() - 0.5)) {
    if (rnd() < 0.3) continue;
    const status = pick(["done", "done", "done", "failed", "stopped", "skipped", "running", "approval"]);
    steps.push({
      id: `s-${node.id}`,
      nodeId: node.id,
      kind: node.kind,
      status,
      branch: node.kind === "condition" ? pick(["yes", "no", null]) : null,
      output: rnd() < 0.8 ? pick(["alpha", "beta ", "", "gamma\nline", `att-${node.id}`]) : null,
      error: status === "failed" || status === "stopped" ? pick(["boom", " spaced error ", "", null, "x".repeat(305)]) : null,
      sequence: sequence++,
    });
  }
  return steps;
}
const asMap = (steps: Any[]) => new Map(steps.map((s) => [s.nodeId, s]));
const ids = (set: Iterable<string>) => [...set];

for (let g = 0; g < 400; g++) {
  const graph = randomGraph();
  const steps = randomSteps(graph);
  const latest = asMap(steps);
  const stepNodes = graph.nodes.filter((n: Any) => !["text", "note", "shape"].includes(n.kind)).map((n: Any) => n.id);
  record(`loopEdges ${g}`, "workflows:walk.loopEdges", { graph }, () => ids(workflowLoopEdges(graph.nodes, graph.edges)));
  for (const start of [{ triggerNodeId: null, fromNodeId: null }, { triggerNodeId: pick(stepNodes), fromNodeId: null }, { triggerNodeId: null, fromNodeId: pick(stepNodes) }, { triggerNodeId: "missing", fromNodeId: null }]) {
    const answered = steps.filter((s) => s.status === "done").map((s) => s.nodeId);
    record(`runScope ${g} ${JSON.stringify(start)}`, "workflows:walk.runScope", { graph, start, answered }, () => {
      const r = runScope(graph, start, new Set(answered));
      return { nodes: ids(r.nodes), reused: ids(r.reused) };
    });
  }
  const scope = rnd() < 0.5 ? stepNodes : stepNodes.filter(() => rnd() < 0.8);
  record(`nextActions ${g}`, "workflows:walk.nextActions", { graph, scope, latest: steps }, () => nextActions(graph, new Set(scope), latest));
  const target = pick(graph.nodes as Any[]);
  record(`soloInputs ${g}`, "workflows:walk.soloInputs", { graph, nodeId: target.id, answered: steps }, () => soloInputs(graph, target.id, latest));
  record(`mediaInputs ${g}`, "workflows:walk.mediaInputs", { graph, nodeId: target.id, latest: steps }, () => mediaInputs(graph, target.id, latest));
  record(`agentFileInputs ${g}`, "workflows:walk.agentFileInputs", { graph, nodeId: target.id, latest: steps }, () => agentFileInputs(graph, target.id, latest));
  record(`stepRecord ${g}`, "workflows:walk.stepRecord", { graph, nodeId: target.id, latest: steps }, () => stepRecord(graph, target, latest));
  record(`ended ${g}`, "workflows:walk.endedWithoutAnswer", { graph, nodeId: target.id, latest: steps }, () => endedWithoutAnswer(graph, target.id, latest));
  record(`unsupported ${g}`, "workflows:walk.unsupportedNode", { graph: { nodes: [target], edges: [] } }, () => unsupportedNode(target));
  // currentAnswers: earlier graphs differ in one node or edge
  const earlier: Record<string, Any> = {};
  for (const s of steps) {
    const roll = rnd();
    if (roll < 0.25) earlier[s.id] = null;
    else if (roll < 0.5) earlier[s.id] = graph;
    else {
      const copy = JSON.parse(JSON.stringify(graph));
      if (rnd() < 0.5) {
        const node = pick(copy.nodes as Any[]);
        node.fields.prompt = "changed";
        if (rnd() < 0.2) node.kind = pick(KINDS);
      } else copy.edges.pop();
      earlier[s.id] = copy;
    }
  }
  record(`currentAnswers ${g}`, "workflows:walk.currentAnswers", { graph, answered: steps, ranWith: earlier }, () => ids(currentAnswers(graph, latest, (step: Any) => earlier[step.id] ?? undefined).keys()));
}

// handmade loop graphs
{
  const n = (id: string, kind = "llm") => ({ id, kind, fields: {} });
  const e = (id: string, from: string, to: string) => ({ id, from, to, type: "text" });
  const graph = { nodes: [n("a", "trigger"), n("b"), n("c"), n("d", "output")], edges: [e("e1", "a", "b"), e("e2", "b", "c"), e("e3", "c", "b"), e("e4", "c", "d"), e("e5", "d", "d")], strokes: [] };
  record("loopEdges handmade", "workflows:walk.loopEdges", { graph }, () => ids(workflowLoopEdges(graph.nodes, graph.edges)));
}

// texts
const longText = "é".repeat(33_000);
const T = (name: string, fn: string, args: Any, run: () => unknown) => record(`text ${fn} ${name}`, "workflows:walk.text", { fn, args }, run);
for (const inputs of [[], [""], ["  a  "], ["a", "b"], ["a", " ", "b\n"], [" x﻿"], [longText], ["a", longText]]) T(JSON.stringify(inputs).slice(0, 40), "inputText", { inputs }, () => inputText(inputs));
for (const [title, task, input] of [["Wf", "Do it", ""], ["Wf \"q\"", "  ", "in"], ["é", "task", "x\ny"]]) T(`${title}|${task}`, "agentStepText", { title, task, input }, () => agentStepText(title as string, task as string, input as string));
for (const text of ["plain", agentStepText("W", "t", "in"), "a\n\n--- input ---\nb\n\n--- input ---\nc"]) for (const files of [0, 1, 3]) T(`${text.length} ${files}`, "agentHandoffText", { text, files }, () => agentHandoffText(text, files));
for (const [system, prompt, input] of [["", "", ""], [" s ", " p ", "i"], ["s", "", "i"]]) T(`${system}|${prompt}|${input}`, "modelStepPrompt", { system, prompt, input }, () => modelStepPrompt(system as string, prompt as string, input as string));
for (const [rule, input] of [["", ""], [" is red ", "text"], ["x", ""]]) T(`${rule}|${input}`, "conditionPrompt", { rule, input }, () => conditionPrompt(rule as string, input as string));
for (const text of ["yes", " Yes.", "NO", "true!", "False", "123 no", "maybe", "", "...", "ſo", "Kyes", "yes no", "\n\ttrue", "noé", "é yes"]) T(JSON.stringify(text), "conditionAnswer", { text }, () => conditionAnswer(text));
for (const provider of ["codex", "grok", "sunra", "higgsfield", "codebot"]) for (const kind of ["image", "video"]) for (const transparent of [false, true]) for (const input of ["", "in"]) for (const prompt of [undefined, " desc "]) {
  const fields = prompt === undefined ? {} : { prompt };
  const specs = { aspect: "16:9", duration: 6, resolution: kind === "video" ? "1080p" : null, transparent, size: null, options: [] };
  T(`${provider} ${kind} ${transparent} ${input} ${prompt}`, "mediaStepPrompt", { fields, kind, input, specs, provider }, () => mediaStepPrompt(fields, kind as Any, input, specs as Any, provider as Any));
}
{
  const specs = { aspect: "1:1", duration: 5, resolution: null, transparent: false, size: null, options: [] };
  T("noresolution", "mediaStepPrompt", { fields: {}, kind: "video", input: "", specs, provider: "grok" }, () => mediaStepPrompt({}, "video", "", specs as Any, "grok"));
}
const inputsSets = [[], [{ from: "a", attachmentId: "1" }], [{ from: "a", attachmentId: "1" }, { from: "b", attachmentId: "2", file: true }, { from: "c", attachmentId: "3" }, { from: "a", attachmentId: "4" }]];
for (const inputs of inputsSets) for (const kind of ["image", "video"]) for (const fields of [{}, { firstFrame: "a", lastFrame: "c" }, { firstFrame: "a", lastFrame: "a" }, { firstFrame: 5 }]) {
  T(`${inputs.length} ${kind} ${JSON.stringify(fields)}`, "mediaImages", { fields, kind, inputs }, () => mediaImages(fields as Any, kind as Any, inputs as Any));
}
const imageSets = [[], [{ role: "reference", path: "/a" }], [{ role: "first", path: "/f" }, { role: "last", path: "/l" }, ...Array.from({ length: 16 }, (_, i) => ({ role: "reference", path: `/r${i}` })), { role: "file", path: "/x" }]];
for (const images of imageSets) for (const provider of ["codex", "grok"]) for (const kind of ["image", "video"]) for (const voice of [null, "ara"]) T(`${images.length} ${provider} ${kind} ${voice}`, "mediaInputText", { provider, kind, images, voice }, () => mediaInputText(provider as Any, kind as Any, images as Any, voice));
for (const voice of ["ara", "zed", 5, undefined]) for (const kind of ["video", "image"]) for (const voices of [true, false]) {
  const fields = voice === undefined ? {} : { voice };
  T(`${voice} ${kind} ${voices}`, "mediaVoice", { fields, kind, voices }, () => mediaVoice(fields as Any, kind as Any, { voices } as Any));
}
for (const account of ["acc", "default", "", 5, undefined]) {
  const fields = account === undefined ? {} : { account };
  T(`${account}`, "mediaAccount", { fields }, () => mediaAccount(fields as Any));
}
writeFileSync(join(out, "walk.json"), `${JSON.stringify(cases)}\n`);
console.log(`walk ${cases.length}`);
