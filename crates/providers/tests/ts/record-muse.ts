// biome-ignore-all lint: fixture recorder script, run by hand.
// Records the TS MuseAgentClient against the scripted fake `muse serve`: wire lines per process, events, results.
// Output: tests/fixtures/muse-<name>.json. Run under Node (as Electron does): node_modules/.bin/tsx
// crates/providers/tests/ts/record-muse.ts [name...]
import { mkdirSync } from "node:fs";
import { fixtures, type Json, record, type Scenario } from "./muse-harness";

const FINGERPRINT = "sha256:cfdb6d2525601b9bac76584ccb0610ab3a5539b5e4f51141f079b99b39fcb4e0";
const initialize = (extra: Json = {}) => ({
  method: "initialize",
  result: {
    schema: { version: 1, fingerprint: FINGERPRINT },
    sessionDurability: "durable",
    grantedCapabilities: ["sessionMcp"],
    serverInfo: { name: "fake-muse", version: "0.0.0" },
    ...extra,
  },
});
const sessionStart = { method: "session/start", result: { session: { sessionId: "$p.sessionId" } } };
const sessionResume = { method: "session/resume", result: { session: { sessionId: "$p.sessionId" } } };
const echo = (method: string) => ({ method, result: { commandId: "$p.commandId" } });
const item = (fields: Json) => ({ notify: "item/started", params: { sessionId: "$p.sessionId", item: fields } });
const note = (method: string, fields: Json, delayMs?: number) => ({
  notify: method,
  params: { sessionId: "$p.sessionId", ...fields },
  ...(delayMs ? { delayMs } : {}),
});
const it = (method: string, fields: Json) => note(method, { item: fields });
const turnDone = (terminal: string, extra: Json = {}) =>
  note("turn/completed", { turnId: "$p.commandId", terminal, ...extra }, 10);
const history = (items: Json[]) => ({
  method: "session/read",
  result: { session: { sessionId: "$p.sessionId" }, history: { mode: "items", items, snapshot: null } },
});
const thread = (extra: Json = {}) => ({
  request: "thread/start",
  params: {
    cwd: "$ws",
    developerInstructions: "Be brief.",
    dynamicTools: [],
    runtimeWorkspaceRoots: ["$ws"],
    ...extra,
  },
});
const turn = (step: number, input: Json[], extra: Json = {}) => ({
  request: "turn/start",
  params: { threadId: `$s${step}.thread.id`, input, ...extra },
});
const text = (value: string) => ({ type: "text", text: value });

const scenarios: Scenario[] = [
  {
    name: "turn-basic",
    script: {
      rules: [
        initialize(),
        {
          method: "model/list",
          result: {
            providerId: "meta",
            models: [
              {
                modelId: "muse-1",
                displayLabel: "Muse 1",
                providerId: "meta",
                variants: ["low", "high"],
                defaultReasoningEffort: "low",
              },
              { modelId: "muse-2", displayLabel: "Muse 2", providerId: "meta", variants: "unknown" },
              { modelId: "other", displayLabel: "Other", providerId: "x" },
            ],
          },
        },
        sessionStart,
        echo("session/setModel"),
        {
          method: "turn/start",
          times: 1,
          save: { turn: "$p.commandId" },
          result: { turnId: "$p.commandId", commandId: "$p.commandId" },
          then: [
            {
              delayMs: 20,
              ...it("item/started", {
                itemId: "a1",
                kind: "agentMessage",
                revision: 1,
                status: "inProgress",
                turnId: "$p.commandId",
                text: "Hel",
              }),
            },
            note("item/delta", { itemId: "a1", delta: "lo wor" }),
            note("item/delta", { itemId: "a1", field: "text", delta: "ld" }),
            it("item/updated", {
              itemId: "a1",
              kind: "agentMessage",
              revision: 2,
              status: "inProgress",
              turnId: "$p.commandId",
              text: "Hello wor",
            }),
            it("item/completed", {
              itemId: "a1",
              kind: "agentMessage",
              revision: 3,
              status: "completed",
              turnId: "$p.commandId",
              text: "Hello world",
            }),
            it("item/completed", {
              itemId: "a1",
              kind: "agentMessage",
              revision: 1,
              status: "completed",
              turnId: "$p.commandId",
              text: "old",
            }),
            it("item/started", {
              itemId: "r1",
              kind: "reasoning",
              revision: 1,
              status: "inProgress",
              turnId: "$p.commandId",
              summary: ["Think"],
            }),
            note("item/delta", { itemId: "r1", field: "summary", delta: "ing" }),
            it("item/completed", {
              itemId: "r1",
              kind: "reasoning",
              revision: 2,
              status: "completed",
              turnId: "$p.commandId",
              summary: ["Thinking", "Done"],
            }),
            it("item/started", {
              itemId: "c1",
              kind: "commandExecution",
              revision: 1,
              status: "inProgress",
              turnId: "$p.commandId",
              commandText: "ls",
              visibleOutput: "",
            }),
            note("item/delta", { itemId: "c1", field: "visibleOutput", delta: "a.txt\n" }),
            it("item/completed", {
              itemId: "c1",
              kind: "commandExecution",
              revision: 2,
              status: "completed",
              turnId: "$p.commandId",
              commandText: "ls",
              visibleOutput: "a.txt\n",
              exitCode: 0,
            }),
            it("item/completed", {
              itemId: "t1",
              kind: "webSearch",
              revision: 1,
              status: "failed",
              turnId: "$p.commandId",
              tool: "search",
              args: '{"q":1}',
              failureReason: "no network",
            }),
            it("item/completed", {
              itemId: "s1",
              kind: "userShell",
              revision: 1,
              status: "completed",
              turnId: "$p.commandId",
              commandText: "pwd",
            }),
            it("item/completed", {
              itemId: "x1",
              kind: "agentMessage",
              revision: 1,
              status: "completed",
              turnId: "another-turn",
              text: "not ours",
            }),
            it("item/completed", { itemId: "k1", kind: "compaction", revision: 1, status: "inProgress", turnId: null }),
            note("item/delta", { itemId: "missing", delta: "nobody" }),
            note("session/tokenUsage", {
              turnId: "$p.commandId",
              cumulative: { promptTokens: 10, totalTokens: 15, outputTokens: 5, cacheReadTokens: 2 },
            }),
            note("other/event", { anything: true }),
            {
              notify: "item/started",
              params: {
                sessionId: "unknown-session",
                item: { itemId: "z", kind: "agentMessage", revision: 1, status: "inProgress" },
              },
            },
            turnDone("completed"),
          ],
        },
        {
          method: "turn/start",
          result: { turnId: "$p.commandId" },
          then: [turnDone("completed")],
        },
        history([
          {
            itemId: "u1",
            kind: "userMessage",
            revision: 1,
            status: "completed",
            turnId: "$v.turn",
            text: "<codebot_turn_context>\nx\n</codebot_turn_context>\n\nhi",
          },
          {
            itemId: "a1",
            kind: "agentMessage",
            revision: 4,
            status: "completed",
            turnId: "$v.turn",
            text: "Hello world!",
          },
          {
            itemId: "r1",
            kind: "reasoning",
            revision: 2,
            status: "completed",
            turnId: "$v.turn",
            summary: ["Thinking", "Done"],
          },
        ]),
      ],
    },
    steps: [
      { request: "initialize", params: { clientInfo: { name: "codebot", version: "1" } } },
      { request: "account/read", params: {} },
      { request: "account/rateLimits/read", params: {} },
      { request: "plugin/list", params: {} },
      { request: "model/list", params: {} },
      thread({ model: "muse-1", turnStyleReminder: true, savedLogins: true }),
      turn(5, [text("hi"), { type: "mention", path: "$ws/a.txt" }, { type: "localImage", path: "$ws/pic.png" }], {
        effort: "high",
        model: "muse-1",
      }),
      { wait: "turn/completed" },
      turn(5, [text("again")], { model: "default" }),
      { wait: "turn/completed", count: 2 },
      { canRelease: true },
      { request: "account/read", params: {} },
      { stop: true },
    ],
  },
  {
    name: "turn-approval",
    script: {
      rules: [
        initialize(),
        sessionStart,
        {
          method: "turn/start",
          save: { turn: "$p.commandId", session: "$p.sessionId" },
          result: { turnId: "$p.commandId" },
          then: [
            note("approval/requested", {
              approvalId: "ap1",
              currentRequirementId: { approvalId: "ap1", sourceIndex: 0 },
              availableChoices: [
                { choiceId: "c-ok", decision: "approved", scope: "once" },
                { choiceId: "c-always", decision: "approved", scope: "session" },
                { choiceId: "c-no", decision: "denied", scope: "once" },
              ],
              subject: { kind: "shell", command: "rm -rf x" },
            }),
            note("approval/requested", {
              approvalId: "ap1",
              currentRequirementId: { approvalId: "ap1", sourceIndex: 0 },
              availableChoices: [],
              subject: { kind: "shell" },
            }),
            note("userInput/requested", {
              userInputId: "u1",
              questions: [
                {
                  id: "q1",
                  header: "Pick",
                  question: "Which one?",
                  options: [{ label: "A", description: "first" }, { label: "B" }],
                  selection: { mode: "single" },
                  extra: true,
                },
                {
                  id: "api_key",
                  header: "Key",
                  question: "Your API key?",
                  options: [],
                  selection: { mode: "multiple" },
                },
              ],
            }),
            { request: "approval/request", params: { x: 1 } },
            { request: "fake/unknown", params: {} },
          ],
        },
        {
          method: "approval/decide",
          when: { choiceId: "c-ok" },
          result: { commandId: "$p.commandId" },
          then: [
            note("approval/resolved", { approvalId: "ap1" }),
            {
              notify: "approval/requested",
              params: {
                sessionId: "$p.sessionId",
                approvalId: "ap2",
                currentRequirementId: { approvalId: "ap2", sourceIndex: 0 },
                availableChoices: [{ choiceId: "x", decision: "abort", scope: "once" }],
                subject: { kind: "write", path: "/tmp/f" },
              },
            },
            {
              notify: "approval/updated",
              params: {
                sessionId: "$p.sessionId",
                approvalId: "ap2",
                currentRequirementId: { approvalId: "ap2", sourceIndex: 1 },
                availableChoices: [
                  { choiceId: "y", decision: "approved", scope: "session" },
                  { choiceId: "x", decision: "abort", scope: "once" },
                ],
                subject: { kind: "write", path: "/tmp/f" },
              },
            },
          ],
        },
        {
          method: "userInput/answer",
          result: { commandId: "$p.commandId" },
          then: [note("userInput/settled", { userInputId: "u1" })],
        },
        {
          method: "approval/decide",
          when: { choiceId: "x" },
          result: { commandId: "$p.commandId" },
          then: [
            {
              delayMs: 20,
              notify: "turn/completed",
              params: { sessionId: "$p.sessionId", turnId: "$v.turn", terminal: "completed" },
            },
          ],
        },
        history([]),
      ],
    },
    steps: [
      { request: "initialize", params: {} },
      thread(),
      turn(1, [text("go")]),
      { wait: "request:item/commandExecution/requestApproval" },
      { wait: "request:item/tool/requestUserInput" },
      { sleep: 100 },
      { respond: 0, result: { decision: "accept" } },
      {
        respond: 1,
        result: { answers: { q1: { answers: ["A", "free words", 3] }, api_key: { answers: ["sk-1234"] } } },
      },
      { wait: "request:item/commandExecution/requestApproval", count: 3 },
      { sleep: 100 },
      { respond: 3, result: { decision: "decline" } },
      { wait: "turn/completed" },
      { canRelease: true },
      { stop: true },
    ],
  },
  {
    name: "approval-stop",
    script: {
      rules: [
        initialize(),
        sessionStart,
        {
          method: "turn/start",
          result: { turnId: "$p.commandId" },
          then: [
            note("approval/requested", {
              approvalId: "ap1",
              currentRequirementId: { approvalId: "ap1", sourceIndex: 0 },
              availableChoices: [{ choiceId: "no", decision: "denied", scope: "once" }],
              subject: { kind: "network" },
            }),
            note("userInput/requested", {
              userInputId: "u9",
              questions: [{ id: "q", header: "H", question: "Q?", options: [], selection: { mode: "single" } }],
            }),
          ],
        },
      ],
    },
    steps: [
      thread(),
      turn(0, [text("go")]),
      { wait: "request:item/tool/requestUserInput" },
      { canRelease: true },
      { release: "$s0.thread.id" },
      { stop: true },
      { request: "account/rateLimits/read", params: {} },
    ],
  },
  {
    name: "turn-failed",
    setup: { apiKey: "sk-muse-test-key-1234567890", agentEnv: { MUSE_TEST_AGENT_ENV: "yes", meta_api_key: "lower" } },
    script: {
      rules: [
        {
          ...initialize(),
          stderr: 'warn: key sk-muse-test-key-1234567890 loaded\n{\n  "a": 1\n}\n\u001b[33mplain\u001b[0m line\n',
        },
        sessionStart,
        {
          method: "turn/start",
          times: 1,
          result: { turnId: "$p.commandId" },
          then: [
            it("item/started", {
              itemId: "a1",
              kind: "agentMessage",
              revision: 1,
              status: "inProgress",
              turnId: "$p.commandId",
              text: "Key: sk-muse-te",
            }),
            note("item/delta", { itemId: "a1", delta: "st-key-1234567890 ok" }),
            note("item/delta", { itemId: "a1", delta: " and sk-muse" }),
            it("item/completed", {
              itemId: "a1",
              kind: "agentMessage",
              revision: 2,
              status: "completed",
              turnId: "$p.commandId",
              text: "Key: sk-muse-test-key-1234567890 ok and sk-muse",
            }),
            turnDone("failed", { error: { message: "HTTP 401 Unauthorized for sk-muse-test-key-1234567890" } }),
          ],
        },
        {
          method: "turn/start",
          times: 1,
          result: { turnId: "$p.commandId" },
          then: [turnDone("failed", { reason: "The model muse-x does not exist or you lack access to it." })],
        },
        { method: "turn/start", times: 1, result: { turnId: "$p.commandId" }, then: [turnDone("failed")] },
        {
          method: "turn/start",
          times: 1,
          result: { turnId: "$p.commandId" },
          then: [turnDone("failed", { reason: "rate limited" })],
        },
        { method: "turn/start", times: 1, result: { turnId: "$p.commandId" }, then: [turnDone("cancelled")] },
        history([]),
      ],
    },
    steps: [
      { request: "initialize", params: {} },
      thread(),
      turn(1, [text("one")]),
      { wait: "turn/completed", count: 1 },
      turn(1, [text("two")]),
      { wait: "turn/completed", count: 2 },
      turn(1, [text("three")]),
      { wait: "turn/completed", count: 3 },
      turn(1, [text("four")]),
      { wait: "turn/completed", count: 4 },
      turn(1, [text("five")]),
      { wait: "turn/completed", count: 5 },
      { stop: true },
    ],
  },
  {
    name: "interrupt-steer",
    script: {
      rules: [
        initialize(),
        sessionStart,
        {
          method: "turn/start",
          times: 1,
          save: { turn: "$p.commandId" },
          result: { turnId: "$p.commandId" },
          then: [
            it("item/started", {
              itemId: "a1",
              kind: "agentMessage",
              revision: 1,
              status: "inProgress",
              turnId: "$p.commandId",
              text: "working",
            }),
          ],
        },
        echo("turn/steer"),
        {
          method: "turn/interrupt",
          result: { commandId: "$p.commandId" },
          then: [
            {
              delayMs: 10,
              notify: "turn/completed",
              params: { sessionId: "$p.sessionId", turnId: "$p.turnId", terminal: "cancelled" },
            },
          ],
        },
        history([]),
        { method: "view/unsubscribe", result: {} },
      ],
    },
    steps: [
      thread(),
      turn(0, [text("go")]),
      { wait: "item/started" },
      turn(0, [text("again")]),
      {
        request: "turn/steer",
        params: { threadId: "$s0.thread.id", input: [text("more"), { type: "mention", path: "/x/y.ts" }] },
      },
      { request: "turn/steer", params: { threadId: "$s0.thread.id", input: [] } },
      { canRelease: true },
      { release: "$s0.thread.id" },
      { request: "turn/interrupt", params: { threadId: "$s0.thread.id" } },
      { wait: "turn/completed" },
      { request: "turn/steer", params: { threadId: "$s0.thread.id", input: [text("late")] } },
      { request: "turn/interrupt", params: { threadId: "$s0.thread.id" } },
      { request: "turn/start", params: { threadId: "nope", input: [text("x")] } },
      { request: "turn/start", params: { input: [text("x")] } },
      { canRelease: true },
      { release: "$s0.thread.id" },
      { request: "turn/start", params: { threadId: "$s0.thread.id", input: [text("x")] } },
      { release: "unknown-thread" },
      { stop: true },
    ],
  },
  {
    name: "compact",
    script: {
      rules: [
        initialize(),
        sessionStart,
        {
          method: "session/compact",
          times: 1,
          result: { commandId: "$p.commandId", status: "accepted" },
          then: [
            it("item/started", { itemId: "k1", kind: "compaction", revision: 1, status: "inProgress", turnId: null }),
            it("item/completed", {
              itemId: "k1",
              kind: "compaction",
              revision: 2,
              status: "completed",
              turnId: null,
              outcome: "compacted",
            }),
          ],
        },
        { method: "session/compact", times: 1, result: { commandId: "$p.commandId", status: "rejected" } },
        {
          method: "session/compact",
          times: 1,
          result: { commandId: "$p.commandId", status: "accepted" },
          then: [
            it("item/completed", {
              itemId: "k2",
              kind: "compaction",
              revision: 1,
              status: "completed",
              turnId: null,
              outcome: "noop",
            }),
          ],
        },
        { method: "turn/start", result: { turnId: "$p.commandId" }, then: [turnDone("completed")] },
        history([]),
      ],
    },
    steps: [
      thread(),
      turn(0, [text("first")]),
      { wait: "turn/completed" },
      { request: "thread/compact/start", params: { threadId: "$s0.thread.id" } },
      { wait: "turn/completed", count: 2 },
      { request: "thread/compact/start", params: { threadId: "$s0.thread.id" } },
      { request: "thread/compact/start", params: { threadId: "$s0.thread.id" } },
      { wait: "turn/completed", count: 4 },
      turn(0, [text("/help")]),
      { wait: "turn/completed", count: 5 },
      { stop: true },
    ],
  },
  {
    name: "history-gap",
    script: {
      rules: [
        initialize(),
        sessionStart,
        sessionResume,
        {
          method: "turn/start",
          result: { turnId: "$p.commandId" },
          then: [
            note("item/started", {
              viewCursor: "c1",
              item: {
                itemId: "a1",
                kind: "agentMessage",
                revision: 1,
                status: "inProgress",
                turnId: "$p.commandId",
                text: "a",
              },
            }),
            note("view/gap", { after: "c1", next: "c4" }),
            note("item/updated", {
              viewCursor: "c2",
              item: {
                itemId: "a1",
                kind: "agentMessage",
                revision: 9,
                status: "inProgress",
                turnId: "$p.commandId",
                text: "skipped",
              },
            }),
            note("item/completed", {
              viewCursor: "c4",
              item: {
                itemId: "a1",
                kind: "agentMessage",
                revision: 4,
                status: "completed",
                turnId: "$p.commandId",
                text: "abcd",
              },
            }),
            turnDone("completed"),
          ],
        },
        {
          method: "view/page",
          when: { cursor: "c1" },
          result: {
            events: [
              {
                method: "item/updated",
                params: {
                  sessionId: "$p.sessionId",
                  viewCursor: "c2",
                  item: {
                    itemId: "a1",
                    kind: "agentMessage",
                    revision: 2,
                    status: "inProgress",
                    turnId: "$v.turn",
                    text: "ab",
                  },
                },
              },
              {
                method: "item/updated",
                params: {
                  sessionId: "$p.sessionId",
                  viewCursor: "c3",
                  item: {
                    itemId: "a1",
                    kind: "agentMessage",
                    revision: 3,
                    status: "inProgress",
                    turnId: "$v.turn",
                    text: "abc",
                  },
                },
              },
            ],
            nextCursor: "c3",
          },
        },
        {
          method: "view/page",
          when: { cursor: "c3" },
          result: {
            events: [{ method: "item/completed", params: { sessionId: "$p.sessionId", viewCursor: "c4" } }],
            nextCursor: "c9",
          },
        },
        {
          method: "session/read",
          result: { session: { sessionId: "$p.sessionId" }, history: { mode: "events", items: null, snapshot: null } },
        },
        {
          method: "view/page",
          when: { cursor: "h2" },
          result: {
            events: [
              {
                method: "item/completed",
                params: {
                  sessionId: "$p.sessionId",
                  item: {
                    itemId: "x1",
                    kind: "fileChange",
                    revision: 1,
                    status: "completed",
                    turnId: "T2",
                    text: "edited",
                  },
                },
              },
              { method: "turn/completed", params: { sessionId: "$p.sessionId", turnId: "T2", terminal: "cancelled" } },
              { method: "turn/completed", params: { sessionId: "$p.sessionId", turnId: "T3", terminal: "failed" } },
              {
                method: "item/completed",
                params: {
                  sessionId: "$p.sessionId",
                  item: {
                    itemId: "n1",
                    kind: "agentMessage",
                    revision: 1,
                    status: "completed",
                    turnId: null,
                    text: "no turn",
                  },
                },
              },
            ],
            nextCursor: null,
          },
        },
        {
          method: "view/page",
          result: {
            events: [
              {
                method: "item/completed",
                params: {
                  sessionId: "$p.sessionId",
                  item: {
                    itemId: "u1",
                    kind: "userMessage",
                    revision: 1,
                    status: "completed",
                    turnId: "T1",
                    text: "hi",
                  },
                },
              },
              {
                method: "item/completed",
                params: {
                  sessionId: "$p.sessionId",
                  item: {
                    itemId: "a1",
                    kind: "agentMessage",
                    revision: 1,
                    status: "completed",
                    turnId: "T1",
                    text: "old",
                  },
                },
              },
              {
                method: "item/updated",
                params: {
                  sessionId: "$p.sessionId",
                  item: {
                    itemId: "a1",
                    kind: "agentMessage",
                    revision: 2,
                    status: "completed",
                    turnId: "T1",
                    text: "new",
                  },
                },
              },
              {
                method: "item/updated",
                params: {
                  sessionId: "$p.sessionId",
                  item: {
                    itemId: "a1",
                    kind: "agentMessage",
                    revision: 1,
                    status: "completed",
                    turnId: "T1",
                    text: "stale",
                  },
                },
              },
              { method: "turn/completed", params: { sessionId: "$p.sessionId", turnId: "T1", terminal: "completed" } },
            ],
            nextCursor: "h2",
          },
        },
      ],
    },
    steps: [
      thread(),
      turn(0, [text("go")]),
      { wait: "turn/completed" },
      { readHistory: "$s0.thread.id", items: "full" },
      { readHistory: "$s0.thread.id", items: "none" },
      { request: "thread/read", params: { threadId: "$s0.thread.id", includeTurns: true } },
      { request: "thread/read", params: { threadId: "$s0.thread.id" } },
      { request: "thread/read", params: {} },
      { request: "thread/resume", params: { threadId: "$s0.thread.id", developerInstructions: "New rules." } },
      { request: "thread/resume", params: { threadId: "resumed-1", cwd: "$ws", model: "muse-2" } },
      { readHistory: "resumed-1", items: "full" },
      { stop: true },
    ],
  },
  {
    name: "errors",
    script: {
      rules: [
        initialize(),
        { method: "model/list", times: 1, result: { providerId: "x", models: [] } },
        { method: "model/list", times: 1, result: { providerId: "meta", models: [{ modelId: 3 }] } },
        { method: "model/list", times: 1, delayMs: 400, result: { providerId: "meta", models: [] } },
        { method: "session/start", proc: 2, error: { code: -32000, message: "boom", data: { kind: "internal" } } },
        { method: "session/start", proc: 3, error: { code: -32000, message: "no kind" } },
        { method: "session/start", proc: 4, result: { session: { sessionId: "other" } } },
        { method: "session/start", proc: 5, result: { session: {} } },
        { method: "session/start", proc: 6, result: { commandId: "wrong", session: { sessionId: "$p.sessionId" } } },
        sessionStart,
        { method: "turn/start", result: { turnId: "different" } },
      ],
    },
    steps: [
      { request: "foo/bar", params: {} },
      { request: "model/list", params: {} },
      { request: "model/list", params: {} },
      { request: "model/list", params: {}, timeoutMs: 150 },
      thread(),
      thread(),
      thread(),
      thread(),
      thread(),
      thread({ cwd: "" }),
      thread(),
      { request: "turn/start", params: { threadId: "$s10.thread.id", input: [] } },
      {
        request: "turn/start",
        params: { threadId: "$s10.thread.id", input: [{ type: "localImage", path: "$ws/missing.png" }] },
      },
      { request: "turn/start", params: { threadId: "$s10.thread.id", input: [{ type: "localImage", path: "$ws" }] } },
      { request: "turn/start", params: { threadId: "$s10.thread.id", input: [{ type: "other" }, 7] } },
      turn(10, [text("go")]),
      { wait: "exit" },
      { canRelease: true },
      { request: "plugin/list", params: {} },
      { stop: true },
    ],
  },
  {
    name: "invalid-item",
    script: {
      rules: [
        initialize(),
        sessionStart,
        {
          method: "turn/start",
          result: { turnId: "$p.commandId" },
          then: [it("item/started", { itemId: "", kind: "agentMessage", revision: 1, status: "inProgress" })],
        },
      ],
    },
    steps: [thread(), turn(0, [text("go")]), { wait: "exit" }, { request: "plugin/list", params: {} }, { stop: true }],
  },
  {
    name: "crash",
    script: {
      rules: [
        initialize(),
        sessionStart,
        {
          method: "turn/start",
          result: { turnId: "$p.commandId" },
          then: [{ delayMs: 20, stderr: "panic: lost\n", exit: 3 }],
        },
      ],
    },
    steps: [thread(), turn(0, [text("go")]), { wait: "exit" }, { canRelease: true }, { stop: true }],
  },
  {
    name: "start-failures",
    script: {
      rules: [
        { ...initialize({ schema: { version: 2, fingerprint: FINGERPRINT } }), proc: 1 },
        { ...initialize({ sessionDurability: "ephemeral" }), proc: 2 },
        { method: "initialize", proc: 3, result: { schema: { version: 1 } } },
        { method: "initialize", proc: 4, noReply: true },
        initialize(),
      ],
    },
    setup: { requestTimeoutMs: 300 },
    steps: [
      { request: "initialize", params: {}, timeoutMs: 3000 },
      { request: "initialize", params: {}, timeoutMs: 3000 },
      { request: "initialize", params: {}, timeoutMs: 3000 },
      { request: "initialize", params: {}, timeoutMs: 3000 },
      { request: "initialize", params: {}, timeoutMs: 3000 },
      { request: "initialize", params: {}, timeoutMs: 3000 },
      { stop: true },
    ],
  },
  {
    name: "missing-executable",
    setup: { missingExecutable: true },
    script: { rules: [] },
    steps: [{ request: "initialize", params: {} }, { request: "initialize", params: {} }, { stop: true }],
  },
  {
    name: "profile",
    setup: { profileGeneration: true },
    script: { rules: [initialize()] },
    steps: [
      { request: "initialize", params: {} },
      { request: "account/read", params: {} },
      { request: "model/list", params: {} },
      thread(),
      { stop: true },
    ],
  },
];

mkdirSync(fixtures, { recursive: true });
const only = process.argv.slice(2);
for (const scenario of scenarios) if (only.length === 0 || only.includes(scenario.name)) await record(scenario);
