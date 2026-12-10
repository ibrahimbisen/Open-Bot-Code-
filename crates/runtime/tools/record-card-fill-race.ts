// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/browser-card-fill.json from the REAL TypeScript: `CodeBotToolRouter.handle` (the
// `codebot_browser` branch, with its abort listener `cancelRequest`, its race with the abort and `endControl`) over the
// REAL `AttentionRegistry` (`cardVault(...).approve`, `respondToApproval`, `cancelRequest`, `clearForTurn`,
// `clearApprovals`), for a `fill_card` call whose card needs the owner's approval.
//
// The browser host is a fake with the shape of `BrowserHost.handleDynamicTool` and its `fill_card`: the tool is raced
// with a page crash, `approve` runs when the card fill is not approved yet, the second fill waits, a failure becomes a
// failed result (`String(error)`), and the control finish runs last. The Vault is a fake with the timing of
// `VaultService.approveCardFill`: a failed check fails at once; the write of an approval ends later (a file write,
// uninterruptible: `vaultWritten`), where the record changes or the write fails; then the rest of `#change`
// (`registerSecrets` and the change events: `vaultChanged`) runs, unless the fiber was interrupted during the write.
//
// A scenario is a list of steps. A step is one or more actions run in one synchronous run (the same tick), then the
// pending work is flushed; the log of the step and the state after it are kept. Every fake logs its calls into one log,
// in call order. The Rust replay (tests/browser_card_fill.rs) runs the same steps on `BrowserRouter` and
// `RegistryAttention` over the Rust registry and compares the logs and the states.
// Run from the repo root:  bun crates/runtime/tools/record-card-fill-race.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Deferred, Effect, Exit } from "effect";
import { ADVANCED_FEATURE_IDS } from "../../../packages/contracts/src/ipc-advanced-features";
import { configureAdvancedFeatureGate } from "../../../src/backend/agent/advanced-feature-gate";
import { AttentionRegistry } from "../../../src/backend/agent/attention-registry";
import { configureBrowserGate } from "../../../src/backend/agent/browser-gate";
import { CodeBotToolRouter } from "../../../src/backend/agent/codebot-tool-router";
import { browserToolsPrimer } from "../../../src/backend/agent/tool-catalog";
import { MessagingThreads } from "../../../src/backend/messaging/messaging-threads";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const plain = (v: any) => (v === undefined ? null : JSON.parse(JSON.stringify(v)));
const PRIMER = JSON.stringify({ browserTools: browserToolsPrimer() });
let fx: any[] = [];
const log = (name: string, value?: any) => fx.push(value === undefined ? [name] : [name, plain(value)]);

export const PAGE = "https://shop.example";
export const FRAMES = ["https://shop.example", "https://pay.example"];
const CARD = { id: "card-1", label: "", last4: "4242" };
const SECRET = { number: "4242424242424242", securityCode: "123", expMonth: 4, expYear: 2030, nameOnCard: "Ada" };
const NOT_APPROVED = "The owner did not approve this card fill. Ask the user, or use request_takeover.";

function strict(name: string, impl: Record<string, any>): any {
  return new Proxy(impl, {
    get(target, key) {
      if (key in target) return (target as any)[key];
      if (typeof key === "symbol" || key === "then" || key === "toJSON") return undefined;
      throw new Error(`fake ${name}.${String(key)} is missing`);
    },
  });
}

/** `error.cause.cause.message ?? error.cause.message ?? error.message`: the text of a wrapped port failure. */
function messageOf(error: any): string {
  return String(error?.cause?.cause?.message ?? error?.cause?.message ?? error?.message ?? error);
}

function failureOf(exit: any): string {
  const reason = exit.cause.reasons.find((r: any) => r._tag === "Fail") ?? exit.cause.reasons[0];
  return messageOf(reason?.error ?? reason?.defect);
}

/** A remembered fill approval covers a fill of the same card on the same page whose frames it all has. */
function covers(approved: any[], cardId: string, page: string, frames: string[]): boolean {
  return approved.some((a) => a.cardId === cardId && a.page === page && frames.every((f) => a.frames.includes(f)));
}

function makeWorld(setup: any) {
  const world = {
    approved: plain(setup.approved ?? []) as any[],
    approveFails: setup.approveFails === true,
    writeFails: setup.writeFails === true,
    running: true,
    fillDone: Deferred.makeUnsafe<void>(),
    crash: Deferred.makeUnsafe<void>(),
  };
  const vaultItems = {
    ready: () => (log("vaultReady"), true),
    status: () => (log("vaultStatus"), "ready"),
    reload: () => (log("reloadVault"), Effect.void),
    listForAgent: (agentId: string) => {
      log("vaultListForAgent", agentId);
      return { logins: [], cards: [plain(CARD)], contacts: [] };
    },
    cardSecret: (cardId: string, agentId: string) => {
      log("cardSecret", { cardId, agentId });
      return cardId === CARD.id ? plain(SECRET) : null;
    },
    cardFillApproved: (cardId: string, page: string, frames: string[]) => {
      const ret = covers(world.approved, cardId, page, frames);
      log("cardFillApproved", { cardId, page, frames, ret });
      return ret;
    },
    approveCardFill: (cardId: string, page: string, frames: string[]) => {
      log("vaultApproveCardFill", { cardId, page, frames, ret: world.approveFails ? "fail" : "ok" });
      // As `VaultService.#change`: a failed check fails at once. The encrypted write (`VaultStore.update`, which is
      // uninterruptible) is a file write that ends later; the record changes once it is written, and a failed write
      // fails then. After the write, `#change` runs `registerSecrets` and the change events (`#emit`) in the same
      // generator, which a fiber interrupted during the write does not reach.
      if (world.approveFails) return Effect.fail({ cause: new Error("Card approval failed.") });
      const write = Effect.promise(() => new Promise<void>((resolve) => setImmediate(resolve))).pipe(
        Effect.andThen(
          Effect.suspend(() => {
            log("vaultWritten", { ok: !world.writeFails });
            if (world.writeFails) return Effect.fail({ cause: new Error("The Vault file could not be written.") });
            world.approved.push({ cardId, page, frames: [...frames] });
            return Effect.void;
          }),
        ),
        Effect.uninterruptible,
      );
      return Effect.gen(function* () {
        yield* write;
        log("vaultChanged");
      });
    },
  };
  return { world, vaultItems };
}

function makeRegistry(vaultItems: any) {
  const logged = (name: string, ret?: (...args: any[]) => any) => (...args: any[]) => {
    const value = ret ? ret(...args) : undefined;
    log(name, { args, ret: value ?? null });
    return value;
  };
  return new AttentionRegistry({
    conversation: strict("registry.conversation", {
      agentForThread: logged("agentForThread", (threadId: string) => (threadId === "thread-1" ? "agent-1" : undefined)),
      publicThreadId: logged("publicThreadId", (_agentId: string, threadId: string) => `pub-${threadId}`),
      ensureSnapshot: logged("ensureSnapshot", (agentId: string, threadId: string) => ({ agentId, threadId, messages: [] })),
      emitConversation: logged("emitConversation"),
    }),
    browser: strict("registry.browser", {
      listTabs: logged("listTabs", () => []),
      toolCanUseTab: logged("toolCanUseTab", () => true),
      beginTakeover: (tabId: string) => (log("beginTakeover", tabId), Effect.void),
      endTakeover: logged("endTakeover"),
    }),
    routines: strict("registry.routines", {
      markNeedsAttention: (turnId: string | null) => log("markNeedsAttention", turnId),
      markRunningForTurn: (turnId: string | null) => log("markRunningForTurn", turnId),
      runsTurn: logged("runsTurn", () => false),
    }),
    approvalAutomation: strict("registry.approvalAutomation", {
      autoApproves: logged("autoApproves", () => false),
      set: () => Effect.succeed({ defaultAutoApprove: false, autoApproveOverrides: {} }),
    }),
    workspaceSandboxed: logged("workspaceSandboxed", () => false),
    confinedWritesAllowed: logged("confinedWritesAllowed", () => false),
    messagingThread: logged("messagingThread", () => false),
    messagingRequestTurn: logged("messagingRequestTurn", () => false),
    approvalChatThread: (agentId: string, threadId: string) => {
      log("approvalChatThread", { agentId, threadId });
      return `chat-${threadId}`;
    },
    emit: (event: any) => log("emit", event),
    emitError: (code: string, error: any, agentId?: string) => log("emitError", { code, error: messageOf(error), agentId: agentId ?? null }),
    emitRuntimeSnapshot: () => log("emitRuntimeSnapshot"),
    passwordVault: null,
    vaultItems,
    apiKeys: null,
    agentName: logged("agentName", () => "Ada"),
    noteVaultChange: logged("noteVaultChange"),
    codexSubagentParent: logged("codexSubagentParent", () => undefined),
    lateAnswerTarget: logged("lateAnswerTarget", () => null),
    sendLateAnswer: logged("sendLateAnswer"),
  } as never);
}

/** The fake `BrowserHost.handleDynamicTool` with the shape of the real `fill_card`. */
function hostCall(world: any, params: any, hooks: any) {
  log("host.begin", { tool: params.tool, threadId: params.threadId, ownerAgentId: params.ownerAgentId, cardVault: hooks.cardVault !== undefined });
  const run = Effect.gen(function* () {
    const vault = hooks.cardVault;
    const cardId = params.arguments.cardId;
    const card = vault?.secret(cardId) ?? null;
    if (!vault || !card) return yield* Effect.fail(new Error("No saved card has this id. Call list_vault_items."));
    if (!vault.approved(cardId, PAGE, FRAMES)) {
      const approved = yield* vault.approve(cardId, PAGE, FRAMES).pipe(Effect.mapError((error: any) => new Error(messageOf(error))));
      log("host.approved", approved);
      if (!approved) return yield* Effect.fail(new Error(NOT_APPROVED));
      if (!vault.approved(cardId, PAGE, FRAMES))
        return yield* Effect.fail(new Error("The card page changed during the approval. Take a fresh snapshot."));
    }
    log("host.fill");
    yield* Deferred.await(world.fillDone);
    return { success: true, contentItems: [{ type: "inputText", text: "Card filled." }] };
  });
  const crashed = Deferred.await(world.crash).pipe(Effect.andThen(Effect.fail(new Error("The page crashed."))));
  return Effect.raceFirst(run, crashed).pipe(
    Effect.catch((error: any) =>
      Effect.sync(() => {
        log("host.failed", error.message);
        return { success: false, contentItems: [{ type: "inputText", text: String(error) }] };
      }),
    ),
    Effect.onInterrupt(() => Effect.sync(() => log("host.interrupted"))),
    Effect.ensuring(Effect.sync(() => log("host.finish"))),
  );
}

function makeRouter(world: any, vaultItems: any, registry: any) {
  const agents = [{ id: "agent-1", name: "Ada", workspacePath: "/workspace" }];
  const snapshot = () => ({ messages: [], activeTurnId: null, revision: 1, threadId: "thread-1" });
  const mailbox = strict("mailbox", {
    findDeliveriesByTurn: () => [{ delivery: { id: "d1", messageId: "m1", sender: { kind: "user" } } }],
    senderMember: () => undefined,
    openTeammateRequestIds: () => [],
    turnServesExternalChat: () => false,
    requesterIds: () => [],
  });
  const conversation = strict("conversation", {
    agentForThread: (threadId: string) => (threadId === "thread-1" ? "agent-1" : null),
    publicThreadId: (_a: string, threadId: string) => `pub-${threadId}`,
    requireKnownAgent: (id: string) => {
      const agent = agents.find((candidate) => candidate.id === id);
      if (!agent) throw new Error(`Unknown agent: ${id}`);
      return agent;
    },
    isExecutionThread: () => false,
    ensureSnapshot: () => snapshot(),
    snapshotWithTurn: () => snapshot(),
    snapshot: () => snapshot(),
    setSnapshot: () => {},
    publishConversation: () => {},
    historyScope: () => null,
  });
  const browser = strict("browser", {
    userControlTabFor: (params: any) => {
      log("userControlTabFor", params.callId);
      return null;
    },
    awaitUserControlRelease: () => Effect.die(new Error("unexpected awaitUserControlRelease")),
    handleDynamicTool: (params: any, options: any) => hostCall(world, params, options),
    endControl: (threadId: string, turnId: string) => log("endControl", { threadId, turnId }),
  });
  const channels = strict("channels", {
    store: strict("channels.store", {
      channelForThread: () => null,
      exists: () => true,
      get: () => ({}),
      ids: () => [],
    }),
    hooks: { remotePerson: () => false, agents: () => [] },
  });
  const tasks = strict("tasks", {
    handleTool: () => Effect.succeed(null),
    taskForThread: () => null,
    isPersonThread: () => true,
    isRoutineThread: () => false,
    isSideThread: () => false,
    recent: () => [],
  });
  const messaging = new MessagingThreads({} as any, mailbox, {} as any);
  Object.defineProperty(messaging, "store", {
    value: strict("messaging.store", { linkForThread: () => null, connections: () => [] }),
  });
  messaging.setOutbound({ keysUnreadable: () => false } as any);
  const hooks = strict("hooks", {
    redactMcp: (t: string) => t,
    redactMcpForAgent: (t: string) => t,
    emitError: (code: string, error: any) => log("router.emitError", { code, error: messageOf(error) }),
    providerVersion: () => null,
    listAgents: () => [{ id: "agent-1" }],
    turnUnfinished: () => false,
    startedTask: () => {},
  });
  return new CodeBotToolRouter({
    store: strict("store", { list: () => agents, agentDefaults: () => ({}), database: strict("database", {}) }),
    mailbox,
    mailboxSync: strict("mailboxSync", {}),
    conversation,
    attention: registry,
    browser,
    browserUploads: strict("browserUploads", {}),
    clientBrowser: undefined,
    fromChrome: () => false,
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
    mcpServers: null,
    marketplaceAppServer: () => null,
    githubConnected: () => false,
    passwordManagerConnected: () => false,
    hooks,
  } as any);
}

const flush = async () => {
  for (let i = 0; i < 20; i++) await new Promise((resolve) => setImmediate(resolve));
};

const scenarios: any[] = [];
async function scenario(name: string, setup: any, steps: string[][]) {
  fx = [];
  configureAdvancedFeatureGate(() => Object.fromEntries(ADVANCED_FEATURE_IDS.map((id) => [id, true])) as any);
  configureBrowserGate(() => true);
  const { world, vaultItems } = makeWorld(setup);
  const registry = makeRegistry(vaultItems);
  const router = makeRouter(world, vaultItems, registry);
  const controller = new AbortController();
  const client: any = {
    provider: "codex",
    get running() {
      return world.running;
    },
    respond: (_id: any, result: any) => log("reply", JSON.parse(JSON.stringify(result).split(JSON.stringify(PRIMER)).join('"<primer>"'))),
    respondError: (_id: any, error: any) => log("replyError", error),
  };
  const request = {
    id: 7,
    method: "item/tool/call",
    params: {
      threadId: "thread-1",
      turnId: "turn-1",
      callId: "call-1",
      namespace: "codebot_browser",
      tool: "fill_card",
      arguments: { tabId: "tab-1", cardId: "card-1", targets: { number: "e1" } },
    },
    signal: controller.signal,
  };
  const otherClient: any = {
    provider: "codex",
    running: true,
    respond: (id: any, result: any) => log("client2.respond", { id, result }),
    respondError: (id: any, error: any) => log("client2.respondError", { id, error }),
  };
  let done = false;
  const answer = (decision: string) => {
    const exit = Effect.runSyncExit(registry.respondToApproval({ requestId: 7, decision }, { owner: true }));
    if (Exit.isFailure(exit)) log("answerFailed", failureOf(exit));
  };
  const actions: Record<string, () => void> = {
    start: () => {
      Effect.runPromise(
        router.handle(client, request as any).pipe(
          Effect.catchCause((cause) =>
            Effect.sync(() => {
              // An interrupted call (the provider stopped waiting) sends nothing.
              if (!/^Cause\(\[Interrupt\(\d+\)\]\)$/.test(String(cause))) log("crash", String(cause));
            }),
          ),
        ),
      ).then(() => {
        done = true;
      });
    },
    accept: () => answer("accept"),
    decline: () => answer("decline"),
    abort: () => controller.abort(),
    clearTurn: () => registry.clearForTurn("thread-1", "turn-1", false),
    clientStop: () => {
      world.running = false;
      registry.clearApprovals(client);
    },
    // Another client's approval with the same request id (the registry keys approvals by request id only).
    otherApproval: () =>
      registry.surfaceApproval(
        otherClient,
        {
          id: 7,
          method: "item/commandExecution/requestApproval",
          params: { threadId: "thread-1", turnId: "turn-2", itemId: "item-2", command: "ls" },
        } as any,
        "command",
      ),
    fillDone: () => Deferred.doneUnsafe(world.fillDone, Effect.void),
    crash: () => Deferred.doneUnsafe(world.crash, Effect.void),
  };
  const recorded: any[] = [];
  for (const group of [["start"], ...steps]) {
    fx = [];
    for (const action of group) actions[action]!();
    await flush();
    recorded.push({
      actions: group,
      log: fx,
      approved: plain(world.approved),
      pending: registry.approvalExecutionThreadId(7) ?? null,
      done,
    });
  }
  scenarios.push({ name, setup, steps: recorded });
}

await scenario("the owner accepts, then the fill ends", {}, [["accept"], ["fillDone"]]);
await scenario("the owner declines", {}, [["decline"]]);
await scenario("abort while the approval waits, then a late accept", {}, [["abort"], ["accept"]]);
await scenario("the owner accepts, then abort during the fill", {}, [["accept"], ["abort"]]);
await scenario("accept and abort in one tick", {}, [["accept", "abort"]]);
await scenario("decline and abort in one tick", {}, [["decline", "abort"]]);
await scenario("abort and accept in one tick", {}, [["abort", "accept"]]);
await scenario("the turn ends while the approval waits", {}, [["clearTurn"]]);
await scenario("the turn ends and the request is aborted in one tick", {}, [["clearTurn", "abort"]]);
await scenario("the client stops while the approval waits", {}, [["clientStop"]]);
await scenario("the Vault cannot record the approval", { approveFails: true }, [["accept"]]);
await scenario("the Vault fails and the request is aborted in one tick", { approveFails: true }, [["accept", "abort"]]);
await scenario("the page crashes while the approval waits, then the owner accepts", {}, [["crash"], ["accept"]]);
await scenario("the owner accepts, the fill ends, then abort", {}, [["accept"], ["fillDone"], ["abort"]]);
await scenario(
  "an approved fill asks nothing, then abort during the fill",
  { approved: [{ cardId: "card-1", page: PAGE, frames: FRAMES }] },
  [["abort"]],
);
await scenario("the owner answers twice", {}, [["decline"], ["accept"]]);
await scenario("another client's approval with the same request id replaces the held one", {}, [
  ["otherApproval"],
  ["accept"],
  ["abort"],
]);
await scenario("the owner declines, then the turn ends", {}, [["decline"], ["clearTurn"]]);
// A Codex client that stops (`stop()`, or `#fail` when the process is lost) aborts its tool requests first, then
// ends; the agent service then clears the client's approvals.
await scenario("the provider stops while the approval waits", {}, [["abort", "clientStop"]]);
// The window between the decision and the end of the Vault write.
await scenario("the Vault write fails after the owner accepts", { writeFails: true }, [["accept"]]);
await scenario("the Vault write fails and the request is aborted in one tick", { writeFails: true }, [
  ["accept", "abort"],
]);
await scenario("the turn ends during the Vault write", {}, [["accept", "clearTurn"], ["fillDone"]]);
await scenario("the client stops during the Vault write", {}, [["accept", "clientStop"], ["fillDone"]]);
await scenario("the provider stops during the Vault write", {}, [["accept", "abort", "clientStop"]]);
await scenario("the page crashes during the Vault write", {}, [["accept", "crash"]]);
await scenario("the page crashes during a failed Vault write", { writeFails: true }, [["accept", "crash"]]);
await scenario("accept, then abort and a second answer in one tick", {}, [["accept", "abort", "accept"]]);

writeFileSync(join(out, "browser-card-fill.json"), `${JSON.stringify({ page: PAGE, frames: FRAMES, scenarios }, null, 1)}\n`);
console.log("browser-card-fill:", scenarios.length, "scenarios", scenarios.reduce((n, s) => n + s.steps.length, 0), "steps");
