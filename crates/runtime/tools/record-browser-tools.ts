// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/browser-tools.json from the REAL TypeScript: `CodeBotToolRouter.handle` for the
// `codebot_browser` namespace (the browser, Vault and takeover tools, the person's own Chrome, the screenshot file, the
// primer) and for `codebot.suggest_marketplace_app`. Every service the router reaches is a fake built from the
// scenario's `state`; the fakes log their side effects. The Rust replay (tests/browser_tools.rs) builds the same fakes
// from the same state and compares the answers, the effects and the saved screenshot files.
// Run from the repo root:  bun crates/runtime/tools/record-browser-tools.ts
import { chmodSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
import { ADVANCED_FEATURE_IDS } from "../../../packages/contracts/src/ipc-advanced-features";
import { configureAdvancedFeatureGate } from "../../../src/backend/agent/advanced-feature-gate";
import { configureBrowserGate } from "../../../src/backend/agent/browser-gate";
import { ClientBrowserFailed } from "../../../src/backend/agent/client-browser-tools";
import { CodeBotToolRouter } from "../../../src/backend/agent/codebot-tool-router";
import { browserToolsPrimer } from "../../../src/backend/agent/tool-catalog";
import { ToolOperationFailed } from "../../../src/backend/agent/tool-operation";
import { MessagingThreads } from "../../../src/backend/messaging/messaging-threads";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const plain = (v: any) => (v === undefined ? null : JSON.parse(JSON.stringify(v)));
let fx: any[] = [];
const log = (name: string, value?: any) => fx.push(value === undefined ? [name] : [name, plain(value)]);
const fail = (message: string) => new ToolOperationFailed({ cause: new Error(message) });
const PRIMER = JSON.stringify({ browserTools: browserToolsPrimer() });

function strict(name: string, impl: Record<string, any>): any {
  return new Proxy(impl, {
    get(target, key) {
      if (key in target) return (target as any)[key];
      if (typeof key === "symbol" || key === "then" || key === "toJSON") return undefined;
      throw new Error(`fake ${name}.${String(key)} is missing`);
    },
  });
}

function features(state: any) {
  const off: string[] = state.featuresOff ?? [];
  return Object.fromEntries(ADVANCED_FEATURE_IDS.map((id) => [id, !off.includes(id)]));
}

/** An answer of a fake: `{ fail }` fails, `"hang"` never ends, `"afterAbort"` ends when the request is aborted. */
function answer(value: any, aborted: Promise<void>, fallback: any): Effect.Effect<any, any> {
  if (value === "hang") return Effect.never;
  if (value === "afterAbort") return Effect.promise(() => aborted).pipe(Effect.as(fallback));
  if (value && typeof value === "object" && "fail" in value) return Effect.fail(fail(value.fail));
  return Effect.succeed(value === undefined ? fallback : value);
}

const ok = (text: string) => ({ success: true, contentItems: [{ type: "inputText", text }] });

function makeRouter(state: any, workspace: string, aborted: Promise<void>) {
  const agentId = state.sender === undefined ? "agent-1" : state.sender;
  const workspacePath = state.workspaceDots ? `${workspace}//./more/..` : workspace;
  const agents = state.knownAgent === false ? [] : [{ id: "agent-1", name: "Ada", workspacePath }];
  const deliveries = () =>
    (state.deliveries ?? [{ id: "d1", messageId: "m1", user: true }]).map((d: any) => ({
      delivery: { id: d.id, messageId: d.messageId, sender: { kind: d.user ? "user" : "agent" } },
    }));
  const snapshot = () => ({ messages: plain(state.snapshotMessages ?? []), activeTurnId: null, revision: 1, threadId: "thread-1" });
  const mailbox = strict("mailbox", {
    findDeliveriesByTurn: () => deliveries(),
    senderMember: (messageId: string) => {
      const id = (state.members ?? {})[messageId];
      return id === undefined ? undefined : { id };
    },
    openTeammateRequestIds: () => Array.from({ length: state.openTeammate ?? 0 }, (_, i) => `r${i}`),
    turnServesExternalChat: () => false,
    requesterIds: () => [],
  });
  const conversation = strict("conversation", {
    agentForThread: (threadId: string) => (threadId === "thread-1" ? agentId : null),
    publicThreadId: (_a: string, threadId: string) => state.publicThread ?? threadId,
    requireKnownAgent: (id: string) => {
      const agent = agents.find((candidate) => candidate.id === id);
      if (!agent) throw new Error(`Unknown agent: ${id}`);
      return agent;
    },
    isExecutionThread: () => state.executionThread === true,
    ensureSnapshot: () => snapshot(),
    snapshotWithTurn: () => snapshot(),
    snapshot: () => snapshot(),
    setSnapshot: () => {},
    publishConversation: () => {},
    historyScope: () => null,
  });
  const store = strict("store", {
    list: () => agents,
    agentDefaults: () => ({}),
    database: strict("database", {
      persistConversationChanges: (input: any) => {
        const message = input.changedMessages[0];
        log("card", {
          agentId: input.agentId,
          threadId: input.threadId,
          turnId: message.turnId,
          itemType: message.itemType,
          text: message.text,
          eventType: input.eventType,
          detail: input.detail,
        });
        if (state.cardFails) throw new Error(state.cardFails);
        return 2;
      },
    }),
  });
  const attention = strict("attention", {
    cancelRequest: (_client: any, id: any, stopped: boolean) => log("cancelRequest", { id, providerStoppedWaiting: stopped }),
    browserTakeoverBlocks: (agent: string, threadId: string, tabId: string | undefined) => {
      log("takeoverBlocks", { agentId: agent, threadId, tabId });
      return state.blocks === true;
    },
    surfaceBrowserTakeover: (_client: any, request: any) => {
      const { signal, ...rest } = request;
      log("surfaceTakeover", rest);
      return answer(state.takeover, aborted, ok("takeover done"));
    },
    requestVaultItem: (_client: any, request: any, params: any) => {
      const { signal, ...rest } = request;
      log("requestVaultItem", { request: rest, params });
      return answer(state.vaultItem, aborted, ok("vault item"));
    },
    listVaultLogins: (params: any) => {
      log("listVaultLogins", params);
      return answer(state.vaultOp, aborted, ok("logins"));
    },
    listVaultItems: (params: any) => {
      log("listVaultItems", params);
      return answer(state.vaultOp, aborted, ok("items"));
    },
    saveVaultItem: (params: any, requestedByPerson: () => boolean) => {
      log("saveVaultItem", { params, requestedByPerson: requestedByPerson() });
      return answer(state.vaultOp, aborted, ok("saved"));
    },
    deleteVaultItem: (params: any) => {
      log("deleteVaultItem", params);
      return answer(state.vaultOp, aborted, ok("deleted"));
    },
    cardVault: (_client: any, request: any, params: any) => {
      const { signal, ...rest } = request;
      log("cardVault", { request: rest, params });
      return state.cardVault === true ? { secret: () => null, approved: () => false, approve: () => Effect.succeed(false) } : undefined;
    },
  });
  const browser = strict("browser", {
    userControlTabFor: (params: any) => {
      log("userControlTabFor", params);
      return state.held ?? null;
    },
    awaitUserControlRelease: (tabId: string) => {
      log("awaitUserControlRelease", tabId);
      return answer(state.release, aborted, undefined);
    },
    handleDynamicTool: (params: any, options: any) => {
      log("handleDynamicTool", { params, cardVault: options.cardVault !== undefined });
      if (state.hostUserControl) return options.onUserControl(state.hostUserControl);
      return answer(state.host, aborted, ok(`host ${params.tool}`));
    },
    endControl: (threadId: string, turnId: string) => log("endControl", { threadId, turnId }),
  });
  const browserUploads = strict("browserUploads", {
    uploadFiles: (agent: string, params: any) => {
      log("uploadFiles", { agentId: agent, params });
      return answer(state.uploads, aborted, ok("uploaded"));
    },
  });
  const vaultItems =
    state.vault === false
      ? undefined
      : {
          reload: () => {
            log("reloadVault");
            return state.reloadFails ? Effect.fail(fail(state.reloadFails)) : Effect.void;
          },
        };
  const clientAnswers: any[] = [...(state.clientAnswers ?? [])];
  const clientBrowser =
    state.clientBrowser === false
      ? undefined
      : {
          tabs: (memberId: string) => (state.chromes ?? {})[memberId] ?? null,
          call: (memberId: string, chrome: string, agent: any, command: any) => {
            log("clientCall", { memberId, chrome, agent, command });
            const next = clientAnswers.shift() ?? { result: {} };
            if (next === "hang") return Effect.never;
            if (next.fail) return Effect.fail(new ClientBrowserFailed(next.fail));
            return Effect.succeed(next.result);
          },
        };
  const channels = strict("channels", {
    store: strict("channels.store", {
      channelForThread: () => state.channel ?? null,
      exists: () => state.channelExists !== false,
      get: () => (state.channelBrowser === undefined ? {} : { browser: state.channelBrowser }),
      ids: () => [],
    }),
    hooks: {
      remotePerson: (id: string) => (state.remotePeople ?? []).includes(id),
      agents: () => state.channelAgents ?? [],
    },
  });
  const tasks = strict("tasks", {
    handleTool: () => Effect.succeed(null),
    taskForThread: () => null,
    isPersonThread: () => state.personThread !== false,
    isRoutineThread: () => false,
    isSideThread: () => false,
    recent: () => [],
  });
  const messaging = new MessagingThreads({} as any, mailbox, {} as any);
  Object.defineProperty(messaging, "store", {
    value: strict("messaging.store", {
      linkForThread: () => (state.messagingLink ? { linkId: "link-1" } : null),
      connections: () => state.connections ?? [],
    }),
  });
  messaging.setOutbound({ keysUnreadable: (id: string) => (state.unreadable ?? []).includes(id) } as any);
  const x = state.mcp;
  const mcpServers = x
    ? {
        list: () => plain(x.list ?? []),
        builtIn: () => [],
        signIns: () => plain(x.signIns ?? []),
        signInFailure: (config: any) => x.signInFailures?.[config.id] ?? null,
        inspect: (config: any, tested?: boolean) => {
          log("mcp.inspect", { id: config.id, tested: tested === true });
          const outcome = x.inspect ?? { toolCount: 1, error: null, tools: ["t"], needs: null };
          return outcome.fail ? Effect.fail(fail(outcome.fail)) : Effect.succeed(outcome);
        },
        redact: (t: string) => t.replace(/mcp-secret-\d+/g, "[mcp]"),
        forAgent: () => [],
        allowsAgent: () => true,
      }
    : null;
  const hooks = strict("hooks", {
    redactMcp: (t: string) => t,
    redactMcpForAgent: (t: string) => t,
    emitError: () => {},
    providerVersion: () => null,
    listAgents: () => (state.agentIds ?? ["agent-1"]).map((id: string) => ({ id })),
    turnUnfinished: () => false,
    startedTask: () => {},
  });
  return new CodeBotToolRouter({
    store,
    mailbox,
    mailboxSync: strict("mailboxSync", {}),
    conversation,
    attention,
    browser,
    browserUploads,
    clientBrowser,
    fromChrome: (deliveryId: string) => (state.chromeDeliveries ?? []).includes(deliveryId),
    vaultItems,
    attachments: strict("attachments", {}),
    channels,
    messaging,
    routines: strict("routines", { handleTool: () => Effect.succeed(null), listFor: () => [] }),
    memories: strict("memories", { handleTool: () => null }),
    waits: strict("waits", { handleTool: () => null }),
    tasks,
    messagePins: strict("messagePins", {}),
    drain: strict("drain", {}),
    tables: null,
    sidebarLayout: null,
    libraryFolders: null,
    videoReader: null,
    mcpServers,
    marketplaceAppServer: (appId: string) => {
      log("marketplaceAppServer", appId);
      return plain(state.installed?.[appId] ?? null);
    },
    githubConnected: () => state.githubConnected === true,
    passwordManagerConnected: (manager: string) => (state.passwordManagers ?? []).includes(manager),
    hooks,
  } as any);
}

const SHOT = /screenshot-\d{4}-\d{2}-\d{2}T\d{2}-\d{2}-\d{2}-\d{3}Z-[0-9a-f]{8}\.(png|jpg)/g;
function normalize(value: any, workspace: string): any {
  const text = JSON.stringify(value).split(JSON.stringify(PRIMER)).join('"<primer>"');
  return JSON.parse(text.split(workspace).join("<workspace>").replace(SHOT, "screenshot-<time>-<id>.$1"));
}

const scenarios: any[] = [];
async function run(name: string, state: any, namespace: string, tool: string, args: any, extra: any = {}) {
  fx = [];
  configureAdvancedFeatureGate(() => features(state) as any);
  configureBrowserGate(() => state.browserOff !== true);
  const workspace = mkdtempSync(join(tmpdir(), "cb-browser-tools-"));
  if (state.workspaceBlocked) writeFileSync(join(workspace, "browser-screenshots"), "not a folder");
  const controller = new AbortController();
  const aborted = new Promise<void>((resolve) => controller.signal.addEventListener("abort", () => resolve(), { once: true }));
  const router = makeRouter(state, workspace, aborted);
  const responses: any[] = [];
  const client: any = {
    provider: "codex",
    running: true,
    respond: (_id: any, result: any) => responses.push({ result: plain(result) }),
    respondError: (_id: any, error: any) => responses.push({ error: plain(error) }),
  };
  const calls = [{ tool, arguments: args }, ...(extra.then ?? [])];
  for (const [index, next] of calls.entries()) {
    const request = {
      id: 7,
      method: "item/tool/call",
      params: { threadId: "thread-1", turnId: "turn-1", callId: "call-1", namespace, tool: next.tool, arguments: next.arguments },
      signal: controller.signal,
    };
    if (index === 0 && extra.abort === "before") controller.abort();
    const before = responses.length;
    const done = Effect.runPromise(
      router.handle(client, request as any).pipe(
        Effect.catchCause((cause) =>
          Effect.sync(() => {
            // An interrupted call (the provider stopped waiting) sends nothing.
            if (!/^Cause\(\[Interrupt\(\d+\)\]\)$/.test(String(cause))) responses.push({ crash: String(cause) });
          }),
        ),
      ),
    );
    if (index === 0 && extra.abort === "during") {
      await new Promise((resolve) => setTimeout(resolve, 20));
      fx.push(["abort"]);
      controller.abort();
    }
    await done;
    await new Promise((resolve) => setTimeout(resolve, 0));
    if (responses.length === before) responses.push({ none: true });
  }
  const folder = join(workspace, "browser-screenshots");
  let files: any[] = [];
  try {
    if (statSync(folder).isDirectory()) {
      files = readdirSync(folder).map((file) => ({
        name: file.replace(SHOT, "screenshot-<time>-<id>.$1"),
        base64: readFileSync(join(folder, file)).toString("base64"),
        mode: statSync(join(folder, file)).mode & 0o777,
      }));
      files.unshift({ folderMode: statSync(folder).mode & 0o777 });
    }
  } catch {}
  chmodSync(workspace, 0o700);
  rmSync(workspace, { recursive: true, force: true });
  scenarios.push(
    normalize(
      {
        name,
        state,
        gate: { features: features(state), browser: state.browserOff !== true },
        namespace,
        tool,
        arguments: args ?? null,
        then: extra.then ?? [],
        abort: extra.abort ?? null,
        responses,
        effects: fx,
        files,
      },
      workspace,
    ),
  );
}

const B = "codebot_browser";
const browser = (name: string, state: any, tool: string, args: any, extra: any = {}) => run(name, state, B, tool, args, extra);
const ok64 = Buffer.from("\x89PNG\r\n\x1a\nreal-ish png bytes").toString("base64");
const png = (data = ok64) => ({ success: true, contentItems: [{ type: "inputText", text: "shot" }, { type: "inputImage", imageUrl: `data:image/png;base64,${data}` }] });
const jpeg = { success: true, contentItems: [{ type: "inputImage", imageUrl: `data:image/jpeg;base64,${Buffer.from("jpeg!").toString("base64")}` }] };

// ---------------------------------------------------------------- gate, agent, channel rules
await browser("browser off", { browserOff: true }, "navigate", { tabId: "tab-1", url: "https://example.com" });
await browser("unknown agent", { sender: null }, "navigate", { tabId: "tab-1", url: "https://example.com" });
await browser("aborted before", {}, "navigate", { tabId: "tab-1", url: "https://example.com" }, { abort: "before" });
for (const [label, channelState] of [
  ["only another member", { channelBrowser: { kind: "member", agentId: "agent-2" }, channelAgents: [{ id: "agent-2", name: "Bob" }] }],
  ["only another member without a name", { channelBrowser: { kind: "member", agentId: "agent-2" } }],
  ["only another member with an empty name", { channelBrowser: { kind: "member", agentId: "agent-2" }, channelAgents: [{ id: "agent-2", name: "" }] }],
  ["only this member", { channelBrowser: { kind: "member", agentId: "agent-1" } }],
  ["every member", { channelBrowser: { kind: "members" } }],
  ["no setting", {}],
  ["nobody", { channelBrowser: { kind: "none" } }],
  ["an unknown kind", { channelBrowser: { kind: "robots" } }],
  ["a channel that is gone", { channelExists: false, channelBrowser: { kind: "none" } }],
] as const)
  await browser(`channel: ${label}`, { channel: "channel-1", publicThread: "public-1", ...channelState }, "navigate", { tabId: "tab-1", url: "https://example.com" });
await browser("channel: an empty channel id", { channel: "", channelBrowser: { kind: "none" } }, "navigate", { tabId: "tab-1" });

// ---------------------------------------------------------------- the person's own Chrome
const member = "member-1";
const key = new Bun.CryptoHasher("sha256").update(member).digest("hex").slice(0, 8);
const tab = (id: string) => `chrome:${key}:c1:${id}`;
const ref = (r: string) => ({ kind: "ref", ref: r, revision: 1 });
const sharing = (more: any = {}) => ({
  chromeDeliveries: ["d1"],
  members: { m1: member },
  chromes: { [member]: [{ chrome: "c1", tabs: [{ id: "t1", url: "https://a.example/", title: "A", active: true }] }] },
  ...more,
});
await browser("chrome: open", sharing({ clientAnswers: [{ result: { tab: { id: "t9", url: "https://b.example/", title: "B", active: true }, text: "Opened." } }] }), "open", { browser: "chrome", url: "https://b.example" });
await browser("chrome: open, second chrome first", sharing({ chromes: { [member]: [{ chrome: "c2", tabs: [] }, { chrome: "c1", tabs: [] }] } }), "open", { browser: "chrome", url: "https://b.example" });
await browser("chrome: open without a Chrome delivery", sharing({ chromeDeliveries: [] }), "open", { browser: "chrome", url: "https://b.example" });
await browser("chrome: open with two requesters", sharing({ deliveries: [{ id: "d1", messageId: "m1", user: true }, { id: "d2", messageId: "m2", user: true }], members: { m1: member, m2: "member-2" } }), "open", { browser: "chrome", url: "https://b.example" });
await browser("chrome: open, member shares nothing", sharing({ chromes: {} }), "open", { browser: "chrome", url: "https://b.example" });
await browser("chrome: open, no client browser", sharing({ clientBrowser: false }), "open", { browser: "chrome", url: "https://b.example" });
await browser("chrome: signed-out person", sharing({ members: {}, chromes: { local: [{ chrome: "c1", tabs: [] }] } }), "open", { browser: "chrome", url: "https://b.example" });
await browser("chrome: open with a bad url", sharing(), "open", { browser: "chrome", url: "not a url" });
await browser("chrome: snapshot", sharing({ clientAnswers: [{ result: { text: "- button \"Go\" [ref=e1]" } }] }), "snapshot", { tabId: tab("t1") });
await browser("chrome: screenshot saved", sharing({ clientAnswers: [{ result: { image: Buffer.from("jpeg bytes").toString("base64") } }] }), "screenshot", { tabId: tab("t1"), save: true });
await browser("chrome: screenshot not saved", sharing({ clientAnswers: [{ result: { image: "aGk=" } }] }), "screenshot", { tabId: tab("t1") });
await browser("chrome: screenshot with ref", sharing(), "screenshot", { tabId: tab("t1"), ref: "e1" });
await browser("chrome: navigate url", sharing(), "navigate", { tabId: tab("t1"), url: "https://c.example" });
await browser("chrome: navigate back", sharing(), "navigate", { tabId: tab("t1"), direction: "back" });
await browser("chrome: navigate nothing", sharing(), "navigate", { tabId: tab("t1") });
await browser("chrome: click ref", sharing({ clientAnswers: [{ result: {} }] }), "click", { tabId: tab("t1"), target: ref("e1") });
await browser("chrome: click ref without revision", sharing(), "click", { tabId: tab("t1"), target: { kind: "ref", ref: "e1" } });
await browser("chrome: click ref text form", sharing(), "click", { tabId: tab("t1"), target: "e12" });
await browser("chrome: click point", sharing(), "click", { tabId: tab("t1"), target: { kind: "point", x: 10.5, y: 20 } });
await browser("chrome: click css", sharing(), "click", { tabId: tab("t1"), target: { kind: "css", selector: "#go" } });
await browser("chrome: click css nth", sharing(), "click", { tabId: tab("t1"), target: { kind: "css", selector: "button", nth: 2 } });
await browser("chrome: click text", sharing(), "click", { tabId: tab("t1"), target: { kind: "text", text: "Go" } });
await browser("chrome: click role", sharing(), "click", { tabId: tab("t1"), target: { kind: "role", role: "button", name: "Go" } });
await browser("chrome: right click", sharing(), "click", { tabId: tab("t1"), target: ref("e1"), button: "right" });
await browser("chrome: double click", sharing(), "click", { tabId: tab("t1"), target: ref("e1"), clickCount: 2 });
await browser("chrome: click with no modifiers", sharing(), "click", { tabId: tab("t1"), target: ref("e1"), modifiers: [] });
await browser("chrome: click and snapshot", sharing({ clientAnswers: [{ result: { text: "clicked" } }, { result: { text: "snapshot" } }] }), "click", { tabId: tab("t1"), target: ref("e1"), snapshot: true });
await browser("chrome: click, snapshot fails", sharing({ clientAnswers: [{ result: { text: "clicked" } }, { fail: { code: "timeout", message: "" } }] }), "click", { tabId: tab("t1"), target: ref("e1"), snapshot: true });
await browser("chrome: click without target", sharing(), "click", { tabId: tab("t1") });
await browser("chrome: type", sharing(), "type", { tabId: tab("t1"), target: ref("e2"), text: "hello", submit: true });
await browser("chrome: type without target", sharing(), "type", { tabId: tab("t1"), text: "hello" });
await browser("chrome: type append", sharing(), "type", { tabId: tab("t1"), target: ref("e2"), text: "x", mode: "append" });
await browser("chrome: press", sharing(), "press", { tabId: tab("t1"), key: "Enter" });
await browser("chrome: press on a target", sharing(), "press", { tabId: tab("t1"), key: "Enter", target: ref("e2") });
await browser("chrome: scroll", sharing(), "scroll", { tabId: tab("t1"), deltaY: 300 });
await browser("chrome: scroll a target", sharing(), "scroll", { tabId: tab("t1"), deltaY: 300, target: ref("e2") });
await browser("chrome: wait for text", sharing(), "wait_for", { tabId: tab("t1"), text: "Done" });
await browser("chrome: wait for time", sharing(), "wait_for", { tabId: tab("t1"), timeoutMs: 1500 });
await browser("chrome: wait for nothing", sharing(), "wait_for", { tabId: tab("t1") });
await browser("chrome: wait for a url", sharing(), "wait_for", { tabId: tab("t1"), url: "https://a.example/*" });
await browser("chrome: close tab", sharing(), "close_tab", { tabId: tab("t1") });
await browser("chrome: hover", sharing(), "hover", { tabId: tab("t1"), target: ref("e1") });
await browser("chrome: submit secret", sharing(), "submit_secret", { tabId: tab("t1"), target: ref("e1") });
await browser("chrome: unknown tool", sharing(), "bogus", { tabId: tab("t1") });
await browser("chrome: other member key", sharing(), "snapshot", { tabId: "chrome:00000000:c1:t1" });
await browser("chrome: tab id with colons", sharing(), "snapshot", { tabId: tab("t1:x:y") });
await browser("chrome: tab id without chrome", sharing(), "snapshot", { tabId: `chrome:${key}` });
for (const code of ["denied", "not-shared", "not-found", "timeout", "failed"])
  await browser(`chrome: failure ${code}`, sharing({ clientAnswers: [{ fail: { code, message: "" } }] }), "snapshot", { tabId: tab("t1") });
await browser("chrome: failure with a message", sharing({ clientAnswers: [{ fail: { code: "failed", message: "Tab crashed." } }] }), "snapshot", { tabId: tab("t1") });
await browser("chrome: denied with a message", sharing({ clientAnswers: [{ fail: { code: "denied", message: "No." } }] }), "snapshot", { tabId: tab("t1") });
await browser("chrome: unknown agent record", sharing({ knownAgent: false }), "snapshot", { tabId: tab("t1") });
await browser("chrome: aborted while Chrome works", sharing({ clientAnswers: ["hang"] }), "snapshot", { tabId: tab("t1") }, { abort: "during" });
await browser("chrome: primer once", sharing({ clientAnswers: [{ result: { text: "one" } }, { result: { text: "two" } }] }), "snapshot", { tabId: tab("t1") }, { then: [{ tool: "snapshot", arguments: { tabId: tab("t1") } }] });

// ---------------------------------------------------------------- Vault, takeovers, the browser host
await browser("takeover", {}, "request_takeover", { tabId: "tab-1", reason: "Solve the captcha." });
await browser("takeover without Vault", { vault: false }, "request_takeover", { tabId: "tab-1", reason: "x" });
await browser("submit secret", {}, "submit_secret", { tabId: "tab-1", target: ref("e1"), kind: "password" });
await browser("takeover answered after abort", { takeover: "afterAbort" }, "request_takeover", { tabId: "tab-1", reason: "x" }, { abort: "during" });
await browser("Vault reload fails", { reloadFails: "The Vault is locked." }, "list_vault_items", {});
await browser("Vault item", { publicThread: "public-1" }, "request_vault_item", { kind: "card" });
await browser("Vault item card asks", { vaultItem: null }, "request_vault_item", { kind: "card" });
await browser("Vault item fails", { vaultItem: { fail: "No Vault." } }, "request_vault_item", { kind: "card" });
await browser("takeover blocks", { blocks: true }, "navigate", { tabId: "tab-1", url: "https://example.com" });
await browser("takeover blocks, snake tab id", { blocks: true }, "click", { tab_id: "tab-2", target: "e1" });
await browser("takeover blocks, numeric tab id", { blocks: true }, "click", { tabId: 5 });
await browser("held tab", { held: "tab-1" }, "navigate", { tabId: "tab-1", url: "https://example.com" });
await browser("held tab, empty id", { held: "" }, "navigate", { tabId: "tab-1", url: "https://example.com" });
await browser("held tab, release fails", { held: "tab-1", release: { fail: "The tab closed." } }, "click", { tabId: "tab-1", target: "e1" });
await browser("upload files", {}, "upload_files", { tabId: "tab-1", target: "e3", paths: ["/tmp/a.txt"] });
await browser("upload fails", { uploads: { fail: "Too large." } }, "upload_files", { tabId: "tab-1", target: "e3", paths: ["/tmp/a.txt"] });
await browser("list logins", {}, "list_logins", { tabId: "tab-1" });
await browser("list logins without Vault", { vault: false }, "list_logins", { tabId: "tab-1" });
await browser("list Vault items", {}, "list_vault_items", {});
await browser("delete Vault item", {}, "delete_vault_item", { id: "v1" });
await browser("Vault op fails", { vaultOp: { fail: "Vault busy." } }, "list_vault_items", {});
for (const [label, more] of [
  ["a person", {}],
  ["an agent", { deliveries: [{ id: "d1", messageId: "m1", user: false }] }],
  ["no delivery", { deliveries: [] }],
  ["a remote member", { members: { m1: "member-9" }, remotePeople: ["member-9"] }],
  ["a local member", { members: { m1: "member-9" }, remotePeople: [] }],
  ["an execution thread of the person", { executionThread: true }],
  ["an execution thread of a task", { executionThread: true, personThread: false }],
  ["a messaging thread", { executionThread: true, messagingLink: true }],
  ["a channel thread", { executionThread: true, channel: "channel-1", channelBrowser: { kind: "members" } }],
] as const)
  await browser(`save Vault item: ${label}`, { publicThread: "public-1", ...more }, "save_vault_item", { kind: "login", url: "https://a.example", username: "ada", password: "pw" });
await browser("navigate", {}, "navigate", { tabId: "tab-1", url: "https://example.com" });
await browser("navigate with a card vault", { cardVault: true }, "fill_fields", { tabId: "tab-1", fields: [{ target: "e1", text: "x" }] });
await browser("raw arguments go to the host", {}, "click", { tab_id: "tab-1", target: "ref=e5", snapshot: "yes" });
await browser("no arguments", {}, "list_tabs", null);
await browser("unknown browser tool", {}, "bogus", { tabId: "tab-1" });
await browser("host fails", { host: { fail: "Browser crashed." } }, "navigate", { tabId: "tab-1", url: "https://example.com" });
await browser("host failure result", { host: { success: false, contentItems: [{ type: "inputText", text: "No such tab." }] } }, "navigate", { tabId: "tab-9" });
await browser("host asks for user control", { hostUserControl: "tab-3" }, "navigate", { tabId: "tab-3", url: "https://example.com" });
await browser("aborted while the host works", { host: "hang", publicThread: "public-1" }, "navigate", { tabId: "tab-1", url: "https://example.com" }, { abort: "during" });
await browser("aborted while the user controls", { held: "tab-1", release: "hang" }, "navigate", { tabId: "tab-1" }, { abort: "during" });
await browser("primer once", {}, "navigate", { tabId: "tab-1" }, { then: [{ tool: "navigate", arguments: { tabId: "tab-1" } }, { tool: "request_takeover", arguments: { tabId: "tab-1", reason: "x" } }] });
const listed = { success: true, contentItems: [{ type: "inputText", text: "{\"tabs\":[]}" }] };
await browser("list tabs", { host: listed }, "list_tabs", {});
await browser("list tabs with Chrome tabs", sharing({ host: listed }), "list_tabs", {});
await browser("list tabs, a Chrome without tabs", sharing({ host: listed, chromes: { [member]: [{ chrome: "c1", tabs: [] }] } }), "list_tabs", {});
await browser("list tabs, two Chromes", sharing({ host: listed, chromes: { [member]: [{ chrome: "c1", tabs: [{ id: "t1", url: "u", title: "A", active: true }] }, { chrome: "c2", tabs: [{ id: 7, title: "B", url: "v", active: false }] }] } }), "list_tabs", {});
await browser("list tabs, two requesters", sharing({ host: listed, deliveries: [{ id: "d1", messageId: "m1", user: true }, { id: "d2", messageId: "m2", user: true }], members: { m1: member, m2: member } }), "list_tabs", {});
await browser("list tabs, no client browser", sharing({ host: listed, clientBrowser: false }), "list_tabs", {});
await browser("screenshot saved", { host: png() }, "screenshot", { tabId: "tab-1", save: true });
await browser("screenshot jpeg saved", { host: jpeg }, "screenshot", { tabId: "tab-1", save: true });
await browser("screenshot lenient base64", { host: png("aGVs\nbG8*=ignored") }, "screenshot", { tabId: "tab-1", save: true });
await browser("screenshot not saved", { host: png() }, "screenshot", { tabId: "tab-1" });
await browser("screenshot save not true", { host: png() }, "screenshot", { tabId: "tab-1", save: "true" });
await browser("screenshot without image", { host: ok("no image") }, "screenshot", { tabId: "tab-1", save: true });
await browser("screenshot gif", { host: { success: true, contentItems: [{ type: "inputImage", imageUrl: "data:image/gif;base64,R0lG" }] } }, "screenshot", { tabId: "tab-1", save: true });
await browser("screenshot failed", { host: { success: false, contentItems: [{ type: "inputImage", imageUrl: `data:image/png;base64,${ok64}` }] } }, "screenshot", { tabId: "tab-1", save: true });
await browser("screenshot folder blocked", { host: png(), workspaceBlocked: true }, "screenshot", { tabId: "tab-1", save: true });
await browser("screenshot of an unknown agent", { host: png(), knownAgent: false }, "screenshot", { tabId: "tab-1", save: true });
await browser("screenshot workspace with dots", { host: png(), workspaceDots: true }, "screenshot", { tabId: "tab-1", save: true });

// ---------------------------------------------------------------- suggest_marketplace_app
const market = (name: string, state: any, args: any) => run(name, state, "codebot", "suggest_marketplace_app", args);
const slack = (more: any = {}) => ({ connectionId: "c1", platform: "slack", enabled: true, lastErrorCode: null, orchestratorAgentId: "agent-1", ...more });
const config = (more: any = {}) => ({
  id: "mcp-1", name: "Aave", transport: "http", enabled: true, command: "", args: [], env: [], envPassthrough: [], workingDirectory: "", url: "https://mcp.aave.example/", headers: [], ...more,
});
await market("market: no arguments", {}, null);
await market("market: app not a string", {}, { app: 5 });
await market("market: unknown app", {}, { app: "nope" });
await market("market: unknown sender", { sender: null }, { app: "slack" });
await market("market: github connected", { githubConnected: true }, { app: "github" });
await market("market: github suggested", {}, { app: "github" });
await market("market: 1Password connected", { passwordManagers: ["onepassword"] }, { app: "onepassword" });
await market("market: Bitwarden connected", { passwordManagers: ["bitwarden"] }, { app: "bitwarden" });
await market("market: Proton Pass suggested", { passwordManagers: ["onepassword"] }, { app: "protonpass" });
await market("market: Slack connected", { connections: [slack()] }, { app: "slack" });
await market("market: Slack without orchestrator", { connections: [slack({ orchestratorAgentId: null })], publicThread: "public-1" }, { app: "slack" });
await market("market: Slack with an empty orchestrator", { connections: [slack({ orchestratorAgentId: "" })] }, { app: "slack" });
await market("market: Slack with a gone orchestrator", { connections: [slack({ orchestratorAgentId: "agent-9" })] }, { app: "slack" });
await market("market: Slack, one of two orphaned", { connections: [slack(), slack({ connectionId: "c2", orchestratorAgentId: null })] }, { app: "slack" });
await market("market: Slack keys unreadable", { connections: [slack()], unreadable: ["c1"] }, { app: "slack" });
await market("market: Slack, unreadable then readable", { connections: [slack(), slack({ connectionId: "c2" })], unreadable: ["c1"] }, { app: "slack" });
await market("market: Slack disabled", { connections: [slack({ enabled: false })] }, { app: "slack" });
await market("market: Slack with an error", { connections: [slack({ lastErrorCode: "auth" })] }, { app: "slack" });
await market("market: Discord connection for Slack", { connections: [slack({ platform: "discord" })] }, { app: "slack" });
await market("market: Telegram connected", { connections: [slack({ platform: "telegram" })] }, { app: "telegram" });
await market("market: WhatsApp unreadable", { connections: [slack({ platform: "whatsapp" })], unreadable: ["c1"] }, { app: "whatsapp" });
await market("market: card fails", { cardFails: "disk full" }, { app: "notion" });
const installed = (more: any = {}, steps: string[] = []) => ({ aave: { config: config(more), setupSteps: steps } });
await market("market: installed and off", { mcp: {}, installed: installed({ enabled: false }) }, { app: "aave" });
await market("market: installed and ready", { mcp: { inspect: { toolCount: 2, error: null, tools: ["a", "b"], needs: null } }, installed: installed() }, { app: "aave" });
await market("market: installed, awaits sign-in", { mcp: { signIns: [{ mcpServerId: "mcp-1", signedIn: false, needsSignIn: true }] }, installed: installed() }, { app: "aave" });
await market("market: installed, not running", { mcp: { inspect: { toolCount: 0, error: "spawn failed mcp-secret-42", tools: [], needs: null } }, installed: installed({ transport: "stdio", url: "", command: "aave-mcp" }, ["Install aave-mcp.", "Run aave-mcp login."]) }, { app: "aave" });
await market("market: installed, error without steps", { mcp: { inspect: { toolCount: 0, error: "boom", tools: [], needs: null } }, installed: installed() }, { app: "aave" });
await market("market: installed, needs key", { mcp: { inspect: { toolCount: 0, error: "401", tools: [], needs: "key" } }, installed: installed() }, { app: "aave" });
await market("market: installed, needs sign-in", { mcp: { list: [config()], inspect: { toolCount: 0, error: "401", tools: [], needs: "sign_in" } }, installed: installed(), publicThread: "public-1" }, { app: "aave" });
await market("market: installed, sign-in card already there", { mcp: { inspect: { toolCount: 0, error: "401", tools: [], needs: "sign_in" } }, installed: installed(), snapshotMessages: [{ turnId: "turn-1", itemType: "mcp-sign-in:mcp-1" }] }, { app: "aave" });
await market("market: installed, probe fails", { mcp: { inspect: { fail: "probe crashed" } }, installed: installed() }, { app: "aave" });
await market("market: installed without MCP servers", { installed: installed() }, { app: "aave" });
await market("market: answers a teammate", { deliveries: [{ id: "d1", messageId: "m1", user: false }], openTeammate: 1 }, { app: "canva" });
await market("market: teammate in a channel", { deliveries: [{ id: "d1", messageId: "m1", user: false }], openTeammate: 1, channel: "channel-1" }, { app: "canva" });
await market("market: teammate and a person", { deliveries: [{ id: "d1", messageId: "m1", user: false }, { id: "d2", messageId: "m2", user: true }], openTeammate: 1 }, { app: "canva" });
await market("market: suggested", { publicThread: "public-1" }, { app: "linear" });

writeFileSync(join(out, "browser-tools.json"), `${JSON.stringify({ primer: PRIMER, scenarios }, null, 1)}\n`);
console.log(`wrote ${scenarios.length} scenarios`);
