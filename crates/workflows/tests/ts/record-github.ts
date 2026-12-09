// Records the GitHub trigger matching (src/backend/workflows/github-matching.ts) and the relay classes
// (src/main/github-relay.ts, webhook-relay.ts) from the REAL TS code into tests/fixtures/github.json.
// Relays are driven with fake ingress/account objects: no network. Run: bun crates/workflows/tests/ts/record-github.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { Effect, Exit } from "effect";
import {
  githubEventFacts,
  githubFilterRefuses,
  githubObjectKey,
  githubTriggerMatches,
  githubTriggerRepositories,
  withoutStaleGitHubRepositories,
  workflowGitHubPayload,
} from "../../../../src/backend/workflows/github-matching";
import { GitHubRelay, receiveGitHubDelivery } from "../../../../src/main/github-relay";
import { WebhookRelay } from "../../../../src/main/webhook-relay";

type Any = any; // biome-ignore lint: recorder
type Case = { name: string; method: string; params: unknown; outcome: { result: unknown } | { error: { message: string } } };
const out = join(import.meta.dirname, "..", "fixtures");
mkdirSync(out, { recursive: true });
const cases: Case[] = [];
const plain = (v: unknown) => JSON.parse(JSON.stringify(v ?? null));
function record(name: string, method: string, params: unknown, run: () => unknown): void {
  try {
    cases.push({ name, method, params, outcome: { result: plain(run()) } });
  } catch (e) {
    cases.push({ name, method, params, outcome: { error: { message: (e as Error).message } } });
  }
}

const repo = (full = "Octo/Repo") => ({ full_name: full });
const user = (login = "alice", type = "User") => ({ login, type });
const issue = (extra: Any = {}) => ({ number: 7, title: "Bug in thing", body: "hello @codebot please look", html_url: "https://github.com/Octo/Repo/issues/7", user: user("bob"), state: "open", labels: [{ name: "bug" }, { name: "" }, { id: 3 }, "x"], author_association: "FIRST_TIME_CONTRIBUTOR", ...extra });
const pull = (extra: Any = {}) => ({ number: 9, title: "Add feature", body: "plain body", html_url: "https://github.com/Octo/Repo/pull/9", user: user("carol"), state: "open", labels: [{ name: "Feature" }], author_association: "MEMBER", base: { ref: "main" }, merged: false, ...extra });
const bodies: Array<[string, string, Any]> = [];
const add = (name: string, event: string, body: Any) => bodies.push([name, event, body]);
const long = (n: number, c = "x") => c.repeat(n);
for (const action of ["opened", "closed", "reopened", "labeled", "assigned", "synchronize", "review_requested", "edited", "unlabeled"]) {
  add(`issues ${action}`, "issues", { action, repository: repo(), sender: user(), issue: issue(), label: { name: "Bug" }, assignee: { login: "Dave" }, requested_reviewer: { login: "Eve" } });
  add(`pr ${action}`, "pull_request", { action, repository: repo(), sender: user(), pull_request: pull(action === "closed" ? { merged: true } : {}), label: { name: "Bug" }, assignee: { login: "Dave" }, requested_reviewer: { login: "Eve" } });
}
add("pr closed unmerged", "pull_request", { action: "closed", repository: repo(), sender: user(), pull_request: pull() });
add("pr opened mention", "pull_request", { action: "opened", repository: repo(), sender: user("codebot[bot]", "Bot"), pull_request: pull({ body: "cc @CodeBot!" }) });
add("issue labeled none", "issues", { action: "labeled", repository: repo(), sender: user(), issue: issue() });
add("issue_comment created", "issue_comment", { action: "created", repository: repo(), sender: user(), issue: issue({ pull_request: {} }), comment: { id: 55, body: "thanks @codebot.", user: user("zed", "Bot"), author_association: "FIRST_TIMER", html_url: "https://x/c" } });
add("issue_comment edited", "issue_comment", { action: "edited", repository: repo(), sender: user(), issue: issue(), comment: { id: 55 } });
add("issue_comment bad id", "issue_comment", { action: "created", repository: repo(), sender: user(), issue: issue(), comment: { id: 0, body: "x" } });
add("issue_comment long", "issue_comment", { action: "created", repository: repo(), sender: user(), issue: issue(), comment: { id: 1, body: long(16_100), user: user("u") } });
add("review submitted", "pull_request_review", { action: "submitted", repository: repo(), sender: user(), pull_request: pull(), review: { id: 12, state: "approved", body: "ping @CODEBOT", user: user("rev"), author_association: "OWNER", html_url: "https://x/r" } });
add("review dismissed", "pull_request_review", { action: "dismissed", repository: repo(), sender: user(), pull_request: pull(), review: { id: 12 } });
for (const conclusion of ["failure", "success", "timed_out", "action_required", "startup_failure", "cancelled"]) add(`check ${conclusion}`, "check_suite", { action: "completed", repository: repo(), sender: user(), check_suite: { conclusion, app: { name: "CI" }, head_branch: "feat", pull_requests: [{ number: 9, base: { ref: "dev" } }] } });
add("check no pr", "check_suite", { action: "completed", repository: repo(), sender: user(), check_suite: { conclusion: "failure", pull_requests: [] } });
add("check requested", "check_suite", { action: "requested", repository: repo(), sender: user(), check_suite: { conclusion: "failure", pull_requests: [{ number: 1 }] } });
add("ping", "ping", { zen: "x" });
add("no repo", "issues", { action: "opened", sender: user(), issue: issue() });
add("bad repo name", "issues", { action: "opened", repository: repo("not a repo"), sender: user(), issue: issue() });
add("repo too long owner", "issues", { action: "opened", repository: repo(`${long(40, "a")}/r`), sender: user(), issue: issue() });
add("no sender", "issues", { action: "opened", repository: repo(), issue: issue() });
add("body array", "issues", []);
add("big payload", "issues", { action: "opened", repository: repo(), sender: user(), issue: issue({ body: long(15_000), title: long(2000), labels: Array.from({ length: 150 }, (_, i) => ({ name: `label-${i}-${long(500)}` })) }) });
add("unicode", "issues", { action: "opened", repository: repo(), sender: user("é"), issue: issue({ title: "日本語 😀 title", body: "@codebot é" }) });
add("mention edge", "issues", { action: "opened", repository: repo(), sender: user(), issue: issue({ body: "mail me@codebot.com or x/@codebot or @codebot-two or (@codebot) or @codebot_ or a@codebot" }) });
add("mention edge 2", "issues", { action: "opened", repository: repo(), sender: user(), issue: issue({ body: "@codebot-two then @codebot" }) });
add("mention kelvin", "issues", { action: "opened", repository: repo(), sender: user(), issue: issue({ body: "K@codebot" }) });
add("float number", "issues", { action: "opened", repository: repo(), sender: user(), issue: issue({ number: 7.5 }) });
add("neg number", "issues", { action: "opened", repository: repo(), sender: user(), issue: issue({ number: -1 }) });

const bots: Array<string | null> = ["codebot", null];
const receivedAt = "2026-04-01T12:00:00.000Z";
for (const [name, event, body] of bodies) for (const bot of bots) {
  const params = { name: event, body, bot };
  record(`facts ${name} ${bot}`, "workflows:github.facts", params, () => githubEventFacts(event, body, bot));
  const facts = githubEventFacts(event, body, bot);
  if (facts) for (const wfEvent of facts.events) {
    record(`payload ${name} ${bot} ${wfEvent}`, "workflows:github.payload", { ...params, nodeId: "node-1", deliveryId: "d-1", event: wfEvent, receivedAt }, () => workflowGitHubPayload("node-1", "d-1", wfEvent, facts, receivedAt));
  }
}
for (const change of [{ kind: "comment", id: 5 }, { kind: "review", id: 6 }, { kind: "issue", number: 7 }, { kind: "label", name: "BuG" }, { kind: "assignee", login: "Dave" }, { kind: "reviewer", login: "EVE" }, { kind: "close" }, { kind: "reopen" }]) {
  record(`objectKey ${JSON.stringify(change)}`, "workflows:github.objectKey", { change }, () => githubObjectKey(change as Any));
}

// filters and trigger matching on a spread of facts
const factSets = bodies.map(([n, e, b]) => githubEventFacts(e, b, "codebot") && ({ n, e, b })).filter(Boolean) as Array<{ n: string; e: string; b: Any }>;
const fieldSets: Any[] = [
  {}, { filters: "notBot" }, { filters: "firstTime" }, { filters: "title", titleText: "bug" }, { filters: "title", titleText: "  " }, { filters: "title", titleText: "NOPE" },
  { filters: "branch", branch: "main", event: "pr.opened" }, { filters: "branch", branch: "dev", event: "pr.checksFailed" }, { filters: "branch", branch: "main", event: "comment" }, { filters: "branch", branch: " ", event: "pr.opened" },
  { labels: "bug" }, { labels: "BUG\nfeature", event: "issue.labeled" }, { labels: "feature" }, { filters: "notBot\nfirstTime\ntitle", titleText: "feat" }, { event: "issue.labeled", labels: "bug" },
];
for (const { n, e, b } of factSets) for (const bot of ["codebot"]) {
  const facts = githubEventFacts(e, b, bot) as Any;
  fieldSets.forEach((fields, i) => record(`filter ${n} #${i}`, "workflows:github.filterRefuses", { name: e, body: b, bot, fields }, () => githubFilterRefuses({ id: "n", kind: "trigger", fields } as Any, facts)));
  for (const event of facts.events) {
    for (const repoFields of [{ repository: "octo/repo" }, { repository: "Octo/Repo", repositories: "Octo/Repo\nother/x\nOCTO/repo" }, { repository: "other/x" }, { repository: "Octo/Repo", repositories: "other/x" }]) {
      const node = { id: "n", kind: "trigger", fields: { trigger: "github", event, ...repoFields } };
      record(`trigger ${n} ${event} ${JSON.stringify(repoFields)}`, "workflows:github.triggerMatches", { name: e, body: b, bot, node }, () => githubTriggerMatches(node as Any, facts));
    }
  }
}
for (const node of [
  { id: "a", kind: "trigger", fields: { trigger: "github", repository: "a/b", repositories: "a/b\nC/d\nc/D\nbad name\n" } },
  { id: "a", kind: "trigger", fields: { trigger: "github", repository: "a/b", repositories: "x/y" } },
  { id: "a", kind: "trigger", fields: { trigger: "github", repository: "bad" } },
  { id: "a", kind: "trigger", fields: { trigger: "manual", repository: "a/b" } },
  { id: "a", kind: "prompt", fields: { trigger: "github", repository: "a/b" } },
  { id: "a", kind: "trigger", fields: { trigger: "github", repository: "a/b" } },
]) record(`triggerRepositories ${JSON.stringify(node.fields)}`, "workflows:github.triggerRepositories", { node }, () => githubTriggerRepositories(node as Any));
for (const graph of [
  { nodes: [{ id: "a", kind: "trigger", fields: { trigger: "github", repository: "a/b", repositories: "x/y\na/b" } }, { id: "b", kind: "prompt", fields: {} }], edges: [], strokes: [] },
  { nodes: [{ id: "a", kind: "trigger", fields: { trigger: "github", repository: "a/b", repositories: "a/b" } }], edges: [], strokes: [] },
  { nodes: [{ id: "a", kind: "trigger", fields: { trigger: "github", repository: "a/b" } }], edges: [], strokes: [] },
  { nodes: [{ id: "a", kind: "trigger", fields: { trigger: "github", repository: "a/b", repositories: "" } }], edges: [], strokes: [] },
]) record(`withoutStale ${JSON.stringify(graph.nodes[0]?.fields)}`, "workflows:github.withoutStale", { graph }, () => withoutStaleGitHubRepositories(graph as Any));

// receiveGitHubDelivery with a fake workflows service
for (const [name, text, saved] of [["valid saved", '{"a":1}', true], ["valid unsaved", '{"a":1}', false], ["invalid json", "{nope", true], ["empty", "", true], ["bom", "﻿{\"a\":1}", true], ["array", "[1,2]", false], ["string", '"x"', true], ["null", "null", true]] as const) {
  const bodyBytes = new TextEncoder().encode(text);
  record(`delivery ${name}`, "workflows:github.deliveryStatus", { bodyBase64: Buffer.from(bodyBytes).toString("base64"), saved }, () => {
    let got: unknown;
    const exit = Effect.runSyncExit(receiveGitHubDelivery({ receiveGitHub: (input: Any) => { got = input.body; return Effect.succeed({ kind: saved ? "saved" : "ignored" }) } } as Any, { event: "issues", deliveryId: "d", body: bodyBytes }));
    void got;
    if (Exit.isFailure(exit)) throw new Error("failed");
    return exit.value.status;
  });
}
{
  // invalid UTF-8 bytes
  const bytes = new Uint8Array([0x7b, 0x22, 0x61, 0x22, 0x3a, 0x22, 0xff, 0x22, 0x7d]);
  record("delivery invalid utf8", "workflows:github.deliveryStatus", { bodyBase64: Buffer.from(bytes).toString("base64"), saved: true }, () => {
    const exit = Effect.runSyncExit(receiveGitHubDelivery({ receiveGitHub: () => Effect.succeed({ kind: "saved" }) } as Any, { event: "issues", deliveryId: "d", body: bytes }));
    if (Exit.isFailure(exit)) throw new Error("failed");
    return exit.value.status;
  });
}

// GitHubRelay and WebhookRelay scenarios
let seed = 31;
const rnd = () => ((seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) / 2 ** 32);
const pick = <T,>(l: readonly T[]): T => l[Math.floor(rnd() * l.length)] as T;
for (let s = 0; s < 60; s++) {
  const log: string[] = [];
  const ingress: Any = {
    acquireGitHub: () => { log.push("acquireGitHub"); return () => log.push("release:github"); },
    acquireWebhooks: () => { log.push("acquireWebhooks"); return () => log.push("release:webhooks"); },
    reconnect: () => log.push("reconnect"),
    githubReady: () => true, webhookReady: () => true, handleGitHub: () => {}, handleWebhooks: () => {},
  };
  let currentToken: string | null = "tok";
  let currentIssued: Any = { ticket: "t", repositories: [] };
  let lastRepos: readonly string[] = [];
  const gh = new GitHubRelay({
    account: { issueGitHubRoute: (_h: string, _t: string, repos: readonly string[]) => { lastRepos = repos; return currentIssued.error ? Effect.fail({ cause: new Error(currentIssued.error) } as Any) : Effect.succeed(currentIssued); } } as Any,
    githubToken: () => Effect.succeed(currentToken),
    ingress: () => ingress,
  });
  const wh = new WebhookRelay({ account: {} as Any, ingress, hostId: () => "h", ensureHost: () => Effect.void });
  const ops: Any[] = [];
  const results: Any[] = [];
  for (let i = 0; i < 25; i++) {
    const names = ["Octo/Repo", "octo/repo", "b/z", "A/y", "é/x", "Z/a", "a/Y"];
    const op = pick([
      { op: "gh.setRepositories", names: Array.from({ length: Math.floor(rnd() * 4) }, () => pick(names)) },
      { op: "gh.setRepositories", names: [] },
      { op: "gh.stop" },
      { op: "gh.routed", name: pick(names) },
      { op: "gh.issueRoute", token: pick(["tok", null]), issued: pick([{ ticket: "tk", repositories: [{ fullName: "Octo/Repo", id: 1 }, { fullName: "B/Z", id: 2 }] }, { error: "network down" }]) },
      { op: "wh.setEnabled", enabled: rnd() < 0.5 },
      { op: "wh.setAccountActive", active: rnd() < 0.5 },
      { op: "wh.refresh" },
      { op: "wh.stop" },
    ]);
    const before = log.length;
    let result: Any = null;
    try {
      switch (op.op) {
        case "gh.setRepositories": gh.setRepositories(op.names); break;
        case "gh.stop": gh.stop(); break;
        case "gh.routed": result = gh.routed(op.name); break;
        case "gh.issueRoute": {
          currentToken = op.token;
          currentIssued = op.issued;
          const exit = await Effect.runPromiseExit(gh.issueRoute("host-1"));
          if (Exit.isSuccess(exit)) result = { ticket: exit.value, repositories: lastRepos };
          else {
            let cause: Any = Exit.isFailure(exit) ? (exit.cause as Any) : null;
            const found = JSON.stringify(exit, (_k, v) => (v instanceof Error ? { message: v.message } : v));
            void cause;
            const m = /"message":"([^"]*)"/.exec(found);
            result = { error: m?.[1] ?? "failed" };
          }
          break;
        }
        case "wh.setEnabled": wh.setEnabled(op.enabled); break;
        case "wh.setAccountActive": wh.setAccountActive(op.active); break;
        case "wh.refresh": wh.refresh(); break;
        case "wh.stop": wh.stop(); break;
      }
    } catch (e) {
      result = { error: (e as Error).message };
    }
    ops.push(op);
    results.push({ result: plain(result), calls: log.slice(before) });
  }
  cases.push({ name: `relay scenario ${s}`, method: "workflows:github.relayScenario", params: { ops }, outcome: { result: results } });
}
// WebhookRelay.registerRoute: the public URL of a route
for (const signalUrl of ["wss://signal.example.com/ws/remote?ticket=abc#frag", "ws://localhost:8080/a/b", "wss://Host.Example.COM:443/x", "ws://h:80/x", "wss://h:8443/x", "ws://user:pw@h.example/x", "wss://signal.example.com", "wss://signal.example.com?x=1", "https://h.example/x", "http://h.example/x", "ws://[::1]:9000/x", "wss://h.example:0443/x", "ws://h.example:080/x"]) {
  for (const routeId of ["route-1", "a b/c?d", "é😀", "x~y!z*'()"]) {
    record(`publicUrl ${signalUrl} ${routeId}`, "workflows:github.publicUrl", { signalUrl, routeId }, () => {
      const relay = new WebhookRelay({ account: { registerWebhookRoute: () => Effect.void, issueRemoteHostTicket: () => Effect.succeed({ signalUrl }), revokeWebhookRoute: () => Effect.void } as Any, ingress: {} as Any, hostId: () => "h", ensureHost: () => Effect.void });
      const exit = Effect.runSyncExit(relay.registerRoute(routeId));
      if (Exit.isFailure(exit)) throw new Error("failed");
      return exit.value;
    });
  }
}
writeFileSync(join(out, "github.json"), `${JSON.stringify(cases)}\n`);
console.log(`github ${cases.length}`);
