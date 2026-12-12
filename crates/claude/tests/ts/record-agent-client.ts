// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const crate = resolve(here, "../..");
const obc = process.env.OBC ?? resolve(crate, "../../..");
const probe = process.env.CODEBOT_CLAUDE_PROBE_BIN;
if (!probe) throw new Error("Set CODEBOT_CLAUDE_PROBE_BIN to the claude-probe binary.");
const data = join(obc, "data", "claude-client", "recorder");
rmSync(data, { recursive: true, force: true });
const home = join(data, "home");
const config = join(home, ".claude");
const work = join(data, "work");
mkdirSync(config, { recursive: true });
mkdirSync(work, { recursive: true });

const BASE_ENV: Record<string, string> = {
  HOME: home,
  PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
  SHELL: "/bin/sh",
  TMPDIR: join(data, "tmp"),
  CLAUDE_CONFIG_DIR: config,
  LANG: "en_US.UTF-8",
};
mkdirSync(BASE_ENV.TMPDIR!, { recursive: true });
for (const key of Object.keys(process.env)) delete process.env[key];
Object.assign(process.env, BASE_ENV);

const { Effect } = await import("effect");
const { query } = await import("@anthropic-ai/claude-agent-sdk");
const { ClaudeAgentClient } = await import("../../../../src/backend/claude-client");
const { agentLaunchPath } = await import("../../../../src/backend/cli");
const { sourceText } = await import("@codebot/i18n/source");

type Dict = Record<string, any>;

const launchPath = (await Effect.runPromise(agentLaunchPath())) as string | null;

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi;
const ISO = /\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z/g;

function normalizer() {
  const ids = new Map<string, string>();
  const rids = new Map<string, string>();
  const text = (value: string): string => {
    let out = value
      .split(probe!)
      .join("$PROBE")
      .split(dirname(probe!))
      .join("$PROBE_DIR")
      .split(work)
      .join("$WORK")
      .split(data)
      .join("$DATA");
    if (launchPath) out = out.split(launchPath).join("$LAUNCH_PATH");
    out = out.split(homedir()).join("$OS_HOME");
    out = out.replace(UUID, (id) => {
      const key = id.toLowerCase();
      if (!ids.has(key)) ids.set(key, `<uuid:${ids.size}>`);
      return ids.get(key)!;
    });
    out = out.replace(/"request_id":"([^"]+)"/g, (_, id: string) => {
      if (!rids.has(id)) rids.set(id, `<rid:${rids.size}>`);
      return `"request_id":"${rids.get(id)}"`;
    });
    return out.replace(ISO, "<time>");
  };
  const value = (input: unknown): unknown => {
    if (typeof input === "string") return text(input);
    if (Array.isArray(input)) return input.map(value);
    if (input && typeof input === "object") {
      const out: Dict = {};
      for (const [key, item] of Object.entries(input)) {
        if (key === "request_id" && typeof item === "string") {
          if (!rids.has(item)) rids.set(item, `<rid:${rids.size}>`);
          out[key] = rids.get(item);
        } else out[text(key)] = value(item);
      }
      return out;
    }
    return input;
  };
  return value;
}

function plainOptions(options: Dict): Dict {
  const out: Dict = {};
  for (const [key, item] of Object.entries(options)) {
    if (item === undefined) continue;
    if (typeof item === "function") {
      out[key] = "<function>";
      continue;
    }
    if (key === "hooks" && item && typeof item === "object") {
      out[key] = Object.fromEntries(
        Object.entries(item as Dict).map(([event, matchers]) => [
          event,
          (matchers as Dict[]).map((matcher) => ({ ...matcher, hooks: (matcher.hooks as unknown[]).length })),
        ]),
      );
      continue;
    }
    if (key === "mcpServers" && item && typeof item === "object") {
      out[key] = Object.fromEntries(
        Object.entries(item as Dict).map(([name, server]) => [
          name,
          server && typeof server === "object" && "instance" in server
            ? { type: server.type, name: server.name, instance: "<sdk>" }
            : server,
        ]),
      );
      continue;
    }
    if (key === "prompt") continue;
    out[key] = JSON.parse(JSON.stringify(item));
  }
  return out;
}

interface Step {
  request?: string;
  params?: Dict;
  wait?: string;
  count?: number;
  waitRequest?: string;
  respond?: number;
  result?: unknown;
  error?: string;
  settle?: number;
  segment?: number;
  stop?: true;
  /** Stops the client and opens a new one, like a quit and relaunch of the app. */
  relaunch?: true;
}

interface Scenario {
  name: string;
  trace: string;
  steps: Step[];
}

const TURN_1 = "11111111-1111-4111-8111-111111111111";
const TURN_2 = "22222222-2222-4222-8222-222222222222";

function oneTurn(name: string, text: string, trace = `golden/traces/${name}.jsonl`): Scenario {
  return {
    name,
    trace,
    steps: [
      { request: "thread/start", params: { cwd: `$WORK/${name}`, model: "haiku", developerInstructions: "Be brief." } },
      {
        request: "turn/start",
        params: { threadId: "$thread", clientTurnId: TURN_1, input: [{ type: "text", text }] },
      },
      { wait: "turn/completed" },
      { settle: 300 },
      { stop: true },
    ],
  };
}

const SCENARIOS: Scenario[] = [
  oneTurn("plain", "Reply with exactly: pong"),
  oneTurn("usage", "Reply with exactly: ok"),
  oneTurn(
    "tool_allow",
    "Use the Write tool to create out.txt in the current directory containing the word hi, then reply: done.",
  ),
  oneTurn(
    "tool_deny",
    "Use the Write tool to create out.txt in the current directory containing the word hi. If denied, reply: denied.",
  ),
  oneTurn("hook_block", "Use the Read tool to read hello.txt in the current directory. If blocked, reply: blocked."),
  oneTurn("image", "What single color is this 1x1 image? One word.", "tests/traces/image.jsonl"),
  {
    name: "set_model",
    trace: "tests/traces/set_model.jsonl",
    steps: [
      {
        request: "thread/start",
        params: { cwd: "$WORK/set_model", model: "haiku", developerInstructions: "Be brief." },
      },
      {
        request: "turn/start",
        params: {
          threadId: "$thread",
          clientTurnId: TURN_1,
          input: [{ type: "text", text: "Reply with exactly: one" }],
        },
      },
      { wait: "turn/completed" },
      { settle: 300 },
      {
        request: "turn/start",
        params: {
          threadId: "$thread",
          clientTurnId: TURN_2,
          model: "claude-sonnet-5-5",
          input: [{ type: "text", text: "Reply with exactly: two" }],
        },
      },
      { wait: "turn/completed" },
      { settle: 300 },
      { stop: true },
    ],
  },
  {
    name: "compaction",
    trace: "tests/traces/compaction.jsonl",
    steps: [
      {
        request: "thread/start",
        params: { cwd: "$WORK/compaction", model: "haiku", developerInstructions: "Be brief." },
      },
      {
        request: "turn/start",
        params: {
          threadId: "$thread",
          clientTurnId: TURN_1,
          input: [{ type: "text", text: "Remember the secret word: kiwi. Reply with: ok" }],
        },
      },
      { wait: "turn/completed" },
      { settle: 300 },
      { request: "thread/compact/start", params: { threadId: "$thread" } },
      { wait: "turn/completed" },
      { settle: 300 },
      { stop: true },
    ],
  },
  {
    name: "resume",
    trace: "tests/traces/resume.jsonl",
    steps: [
      {
        request: "thread/start",
        params: { cwd: "$WORK/resume", model: "haiku", developerInstructions: "Be brief." },
      },
      {
        request: "turn/start",
        params: {
          threadId: "$thread",
          clientTurnId: TURN_1,
          input: [{ type: "text", text: "Remember the secret word: kiwi. Reply with: ok" }],
        },
      },
      { wait: "turn/completed" },
      { settle: 300 },
      { relaunch: true },
      { segment: 1 },
      {
        request: "thread/resume",
        params: { threadId: "$thread", cwd: "$WORK/resume", model: "haiku", developerInstructions: "Be brief." },
      },
      {
        request: "turn/start",
        params: {
          threadId: "$thread",
          clientTurnId: TURN_2,
          input: [{ type: "text", text: "What was the secret word? Reply with the word only." }],
        },
      },
      { wait: "turn/completed" },
      { settle: 300 },
      { stop: true },
    ],
  },
  {
    name: "interrupt",
    trace: "golden/traces/interrupt.jsonl",
    steps: [
      {
        request: "thread/start",
        params: { cwd: "$WORK/interrupt", model: "haiku", developerInstructions: "Be brief." },
      },
      {
        request: "turn/start",
        params: {
          threadId: "$thread",
          clientTurnId: TURN_1,
          input: [
            {
              type: "text",
              text: 'Run exactly this Bash command: node -e "setTimeout(()=>{},30000)" and then reply done.',
            },
          ],
        },
      },
      { wait: "item/started", count: 1 },
      { settle: 300 },
      { request: "turn/interrupt", params: { threadId: "$thread", turnId: TURN_1 } },
      { wait: "turn/completed" },
      { settle: 300 },
      { stop: true },
    ],
  },
];

function substitute(value: unknown, thread: string | null): unknown {
  if (typeof value === "string") {
    const replaced = value.split("$WORK").join(work);
    return replaced === "$thread" ? thread : replaced;
  }
  if (Array.isArray(value)) return value.map((item) => substitute(item, thread));
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, substitute(item, thread)]));
  return value;
}

function readWire(file: string): Dict[] {
  let text = "";
  try {
    text = readFileSync(file, "utf8");
  } catch {
    return [];
  }
  const processes: Dict[] = [];
  for (const line of text.split("\n").filter(Boolean)) {
    const entry = JSON.parse(line) as Dict;
    if ("argv" in entry) processes.push({ argv: entry.argv, env: {}, in: [] });
    const current = processes.at(-1);
    if (!current) continue;
    if ("env" in entry) {
      const env: Dict = {};
      for (const [key, value] of Object.entries(entry.env as Dict).sort(([a], [b]) => (a < b ? -1 : 1)))
        if (!key.startsWith("CLAUDE_PROBE_")) env[key] = value;
      current.env = env;
    }
    if ("in" in entry) current.in.push(JSON.parse(entry.in as string));
    if ("mismatch" in entry) current.mismatch = entry.mismatch;
    if ("end" in entry) current.end = entry.end;
  }
  return processes;
}

async function waitFor(check: () => boolean, label: string, ms = 10_000): Promise<void> {
  const started = Date.now();
  while (!check()) {
    if (Date.now() - started > ms) throw new Error(`timed out waiting for ${label}`);
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
}

async function runScenario(scenario: Scenario): Promise<Dict> {
  const wireFile = join(data, `${scenario.name}.wire.jsonl`);
  rmSync(wireFile, { force: true });
  process.env.CLAUDE_PROBE_FAKE = join(crate, scenario.trace);
  process.env.CLAUDE_PROBE_SEGMENT = "0";
  process.env.CLAUDE_PROBE_RECORD = wireFile;
  mkdirSync(join(work, scenario.name), { recursive: true });
  const options: Dict[] = [];
  const createQuery = (params: Dict) => {
    options.push(plainOptions(params.options ?? {}));
    return query(params as never);
  };
  const cli = { executable: probe!, version: "2.1.336", source: "system" as const };
  const events: Dict[] = [];
  const requests: Dict[] = [];
  const open = () => {
    const client = new ClaudeAgentClient(
      cli,
      createQuery as never,
      undefined,
      30_000,
      () => [],
      undefined,
      undefined,
      undefined,
      undefined,
      () => ({ CLAUDE_CONFIG_DIR: config }),
      undefined,
      undefined,
      () => false,
      undefined,
      () => false,
    );
    client.on("notification", (notification: Dict) =>
      events.push({ notification: notification.method, params: notification.params }),
    );
    client.on("request", (request: Dict) => {
      requests.push(request);
      events.push({ request: request.method, id: request.id, params: request.params });
      request.signal?.addEventListener?.("abort", () => events.push({ cancelled: request.id }), { once: true });
    });
    client.on("exit", (error: Error) => events.push({ exit: error.message }));
    client.on("diagnostic", (message: string) => events.push({ diagnostic: message }));
    client.start();
    return client;
  };
  let client = open();
  let thread: string | null = null;
  const results: Dict[] = [];
  for (const step of scenario.steps) {
    if (step.segment !== undefined) process.env.CLAUDE_PROBE_SEGMENT = String(step.segment);
    if (step.request) {
      events.push({ step: step.request });
      const params = substitute(step.params ?? {}, thread);
      const outcome = await Effect.runPromise(
        Effect.result(client.request(step.request, params, (value: unknown) => value)),
      );
      if (outcome._tag === "Success") {
        results.push({ request: step.request, result: outcome.success });
        if (step.request === "thread/start") thread = (outcome.success as Dict).thread.id;
      } else {
        const cause = (outcome.failure as Dict).cause ?? outcome.failure;
        results.push({ request: step.request, error: cause instanceof Error ? cause.message : String(cause) });
      }
    }
    if (step.wait) {
      const method = step.wait;
      const seen = step.count ?? events.filter((event) => event.notification === method).length + 1;
      await waitFor(() => events.filter((event) => event.notification === method).length >= seen, method);
    }
    if (step.waitRequest) {
      const method = step.waitRequest;
      await waitFor(() => requests.some((request) => request.method === method && !request.answered), method);
    }
    if (step.respond !== undefined) {
      const request = requests[step.respond]!;
      request.answered = true;
      events.push({ step: "respond", id: request.id });
      if (step.error) client.respondError(request.id, { code: -32000, message: step.error });
      else client.respond(request.id, step.result);
    }
    if (step.settle) await new Promise((resolve) => setTimeout(resolve, step.settle));
    if (step.stop) {
      events.push({ step: "stop" });
      await Effect.runPromise(client.stop());
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
    if (step.relaunch) {
      events.push({ step: "relaunch" });
      await Effect.runPromise(client.stop());
      await waitFor(() => {
        try {
          return readFileSync(wireFile, "utf8").includes('"end"');
        } catch {
          return false;
        }
      }, "the end of the first process");
      await new Promise((resolve) => setTimeout(resolve, 200));
      client = open();
    }
  }
  const normalize = normalizer();
  const wire = readWire(wireFile);
  return {
    name: scenario.name,
    trace: scenario.trace,
    steps: scenario.steps,
    results: normalize(results),
    events: normalize(events),
    options: normalizer()(options),
    wire: normalizer()(wire),
  };
}

const TEXT_KEYS = [
  "error.provider.acpNoAnswer",
  "error.agent.turnStalled",
  "error.provider.claudeTurnActive",
  "error.provider.usageLimitReached",
  "status.provider.retryUnreachable",
  "status.provider.retryServerError",
  "status.provider.retryRecovered",
  "error.agent.claudeSandboxBlocked",
  "error.provider.claudeCustomEndpointBilling",
  "error.provider.claudeApiKeyNoCredit",
  "error.provider.claudeAccountNoCredit",
  "error.provider.claudeServiceBlocked",
  "error.provider.signInExpired",
  "error.agent.claudeNoSandbox",
  "error.backend.steerTurnChanged",
  "status.provider.claudeFastModeNeedsUsageCredits",
  "status.provider.claudeFastModeNotOnPlan",
  "status.provider.claudeFastModeNotFirstParty",
  "status.provider.claudeFastModeModelNotAllowed",
  "status.provider.claudeFastModeTurnedOff",
  "status.provider.claudeFastModeUnavailable",
  "status.agent.claudeWriteOutside",
  "error.lock.commandAsk",
  "error.lock.containerMissing",
  "error.lock.claudeStrictNoSandbox",
  "error.lock.containerFailed",
  "error.workflow.modelImageType",
  "status.messaging.approve",
  "status.agent.planStop",
  "status.agent.planApprovalHeader",
  "status.agent.planApprovalEmpty",
  "status.agent.planApprovalDetail",
  "status.agent.planApproveDetail",
  "status.agent.planStopDetail",
];

const scenarios: Dict[] = [];
for (const scenario of SCENARIOS) {
  scenarios.push(await runScenario(scenario));
  console.log(`recorded ${scenario.name}`);
}
const texts = Object.fromEntries(TEXT_KEYS.map((key) => [key, sourceText(key as never)]));
writeFileSync(
  join(crate, "tests", "fixtures", "agent-client.json"),
  `${JSON.stringify({ launchPath: launchPath === null ? null : "$LAUNCH_PATH", texts, scenarios }, null, 1)}\n`,
);
process.exit(0);
