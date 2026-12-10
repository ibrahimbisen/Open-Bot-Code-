// biome-ignore-all lint: recorder script, run by hand with bun.
// Records the hostAdmin channels of the Electron app for `crates/host-admin/tests/parity.rs`: the real handlers of
// src/main/ipc/host-admin-handlers.ts over the real stores of application-services.ts (same files, same change
// callbacks) in a temporary data folder, with fakes of the services of other streams that note each call. Run from
// the repository root:
//   bun --preload ./crates/host-admin/tools/electron-stub.ts crates/host-admin/tools/record-host-admin.ts
import { chmodSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Effect, Schema } from "effect";
import { errorReference } from "../../../packages/user-errors/src/reference";
import {
  advancedFeaturesControl,
  createAdvancedFeaturesPreferenceStore,
} from "../../../src/main/advanced-features-store";
import { AgentAccessStore } from "../../../src/main/agent-access-store";
import {
  AgentMemoryLimitPreferenceStore,
  reloadingAgentMemoryLimit,
} from "../../../src/main/agent-memory-limit-preference-store";
import { browserSwitchControl, createBrowserSwitchPreferenceStore } from "../../../src/main/browser-switch-store";
import {
  browserTabLimitControl,
  createBrowserTabLimitPreferenceStore,
} from "../../../src/main/browser-tab-limit-store";
import { BrowsingMemoryPreferenceStore } from "../../../src/main/browsing-memory-preference-store";
import {
  cacheExpiryCompactionControl,
  createCacheExpiryCompactionPreferenceStore,
} from "../../../src/main/cache-expiry-compaction-preference-store";
import {
  claudeChromeControl,
  createClaudeChromePreferenceStore,
} from "../../../src/main/claude-chrome-preference-store";
import {
  claudeCompactWindowControl,
  createClaudeCompactWindowPreferenceStore,
} from "../../../src/main/claude-compact-window-preference-store";
import {
  claudeUserSetupControl,
  createClaudeUserSetupPreferenceStore,
} from "../../../src/main/claude-user-setup-preference-store";
import { HostSignalHomeService } from "../../../src/main/host-signal-home";
import { HostTurnLimitsPreferenceStore } from "../../../src/main/host-turn-limits-preference-store";
import { HostVoiceModelService } from "../../../src/main/host-voice-model";
import { registerIpcGroup } from "../../../src/main/ipc/define-ipc-group";
import { hostAdminIpcHandlers } from "../../../src/main/ipc/host-admin-handlers";
import { MachineAlertMonitor, MachineAlertPreferenceStore } from "../../../src/main/machine-alerts";
import { MemoryReviewPreferenceStore } from "../../../src/main/memory-review-preference-store";
import { ModelNames } from "../../../src/main/model-names";
import { ModelVisibility } from "../../../src/main/model-visibility";
import {
  createProjectScaffoldPreferenceStore,
  projectScaffoldControl,
} from "../../../src/main/project-scaffold-preference-store";
import { PromptCacheTtlPreferenceStore } from "../../../src/main/prompt-cache-ttl-preference-store";
import { CredentialFileTooLarge, CredentialStoreFailure } from "../../../src/main/provider-credential-store";
import {
  createProviderEnvironmentPreferenceStore,
  providerEnvironmentControl,
} from "../../../src/main/provider-environment-store";
import {
  createProviderInstancePreferenceStore,
  providerInstanceControl,
} from "../../../src/main/provider-instance-store";
import {
  memberAuditChanges,
  memberAuditName,
  ServerAuditStore,
  serverAuditNames,
} from "../../../src/main/server-audit-store";
import { ServerPersonalityPreferenceStore } from "../../../src/main/server-personality-preference-store";
import { ServerTimezonePreferenceStore } from "../../../src/main/server-timezone-preference-store";
import { SkillLearningPreferenceStore } from "../../../src/main/skill-learning-preference-store";
import { CASES, type Case, MEMBER_AUDIT_CASES, type State } from "./host-admin-cases";

const FILES = {
  serverTimezone: "codebot-server-timezone-v1.json",
  serverPersonality: "codebot-server-personality-v1.json",
  hostTurnLimits: "codebot-host-turn-limits-v1.json",
  agentMemoryLimit: "codebot-agent-memory-limit-v1.json",
  memoryReview: "codebot-memory-review-v1.json",
  skillLearning: "codebot-skill-learning-v1.json",
  browsingMemory: "codebot-browsing-memory-v1.json",
  promptCacheTtl: "codebot-prompt-cache-ttl-v1.json",
  claudeUserSetup: "codebot-claude-user-setup-v1.json",
  claudeChrome: "codebot-claude-chrome-v1.json",
  cacheExpiryCompaction: "codebot-cache-expiry-compaction-v1.json",
  claudeCompactWindow: "codebot-claude-compact-window-v1.json",
  projectScaffold: "codebot-project-scaffold-v1.json",
  advancedFeatures: "codebot-advanced-features-v1.json",
  browserSwitch: "codebot-browser-switch-v1.json",
  browserTabLimit: "codebot-browser-tab-limit-v1.json",
  machineAlerts: "codebot-machine-alerts-v1.json",
  signalHome: "codebot-signal-home-v1.json",
  providerEnvironment: "codebot-provider-environment-v1.json",
  providerInstances: "codebot-provider-instances-v1.json",
  modelVisibility: "codebot-model-visibility-v1.json",
  modelNames: "codebot-model-names-v1.json",
  agentAccess: "codebot-agent-access-v1.json",
  serverAudit: "codebot-server-audit-v1.json",
} as const;

class AgentLifecycleFailed extends Schema.TaggedError<AgentLifecycleFailed>()("AgentLifecycleFailed", {
  operation: Schema.String,
  cause: Schema.Defect(),
}) {}

const TRUSTED_EVENT = { senderFrame: { url: "codebot-app://app/index.html" } };
const handlers = (globalThis as Record<string, unknown>).__hostAdminHandlers as Map<
  string,
  (event: unknown, payload: unknown) => unknown
>;

/** A failure that the fakes give: the message and the reference, as `ServiceError` in the Rust fakes. */
function failure(spec: { message: string; reference?: string | null }): Error {
  const error = new Error(spec.message);
  if (spec.reference) Object.assign(error, { reference: spec.reference });
  return error;
}

function isFailure(value: unknown): value is { __error: { message: string; reference?: string | null } } {
  return typeof value === "object" && value !== null && "__error" in value;
}

/** `{"$bytes": base64}` of the fixtures is a `Uint8Array` in Electron's IPC. */
function revive(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(revive);
  if (value && typeof value === "object") {
    const entries = Object.entries(value);
    if (entries.length === 1 && entries[0]?.[0] === "$bytes" && typeof entries[0][1] === "string")
      return new Uint8Array(Buffer.from(entries[0][1], "base64"));
    return Object.fromEntries(entries.map(([key, item]) => [key, revive(item)]));
  }
  return value;
}

function plain(value: unknown): unknown {
  if (value instanceof Uint8Array) return { $bytes: Buffer.from(value).toString("base64") };
  if (Array.isArray(value)) return value.map(plain);
  if (value && typeof value === "object")
    return Object.fromEntries(
      Object.entries(value).flatMap(([key, item]) => (item === undefined ? [] : [[key, plain(item)]])),
    );
  return value;
}

async function services(folder: string, state: State, note: (...call: unknown[]) => void) {
  const path = (name: keyof typeof FILES) => join(folder, FILES[name]);
  const notify = () => note("notify_provider_settings_changed");
  const service = {
    listAgents: () => state.agents,
    listModels: () => state.models,
    getStatus: () => ({ providers: state.providers }),
    memoryLimitChanged: () => note("memory_limit_changed"),
    providerSpawnSettingsChanged: (provider: string) =>
      Effect.sync(() => note("provider_spawn_settings_changed", provider)),
  };
  const members = () => (state.teamServerId === null ? [] : state.members);

  const serverTimezone = new ServerTimezonePreferenceStore(path("serverTimezone"), () => state.systemTimezone);
  const voices = {
    getModelStatuses: () =>
      Effect.sync(() => {
        note("get_model_statuses");
        return state.voice.statuses;
      }),
    getSettings: () => state.voice.settings,
    setSettings: (settings: { modelId: string }) =>
      Effect.sync(() => {
        note("set_settings", settings);
        state.voice.settings = settings as never;
        return settings;
      }),
    downloadModel: (modelId: string) =>
      Effect.sync(() => {
        note("start_download", modelId);
        return { modelId, phase: "downloading", progress: 0, message: null };
      }),
    cancelModelDownload: (modelId: string) =>
      Effect.sync(() => {
        note("cancel_model_download", modelId);
        return { modelId, phase: "missing", progress: null, message: null };
      }),
    removeModel: (modelId: string) =>
      Effect.sync(() => {
        note("remove_model", modelId);
        return { modelId, phase: "missing", progress: null, message: null };
      }),
    on: () => undefined,
    off: () => undefined,
  };
  const voiceModel = new HostVoiceModelService(voices as never);
  const signalHome = new HostSignalHomeService({
    path: path("signalHome"),
    fetch: async (url: string) => {
      note("fetch", url);
      return new Response(null, { status: state.signalFetchStatus });
    },
    listHomes: () => {
      const hostId = state.teamServerId ?? undefined;
      if (!hostId || !state.apiOnline) return Effect.succeed([]);
      return Effect.suspend(() => {
        note("list_remote_signal_homes", hostId);
        const homes = state.signalHomes;
        return isFailure(homes) ? Effect.fail({ cause: failure(homes.__error) }) : Effect.succeed(homes);
      });
    },
    currentHome: () => state.currentSignalHome,
    followHome: () => Effect.sync(() => note("follow_signal_home")),
  });
  const hostTurnLimits = new HostTurnLimitsPreferenceStore(path("hostTurnLimits"), () => null);
  const serverPersonality = new ServerPersonalityPreferenceStore(path("serverPersonality"));
  const agentMemoryLimitStore = new AgentMemoryLimitPreferenceStore(path("agentMemoryLimit"));
  const memoryReview = new MemoryReviewPreferenceStore(path("memoryReview"));
  const skillLearning = new SkillLearningPreferenceStore(path("skillLearning"));
  const browsingMemory = new BrowsingMemoryPreferenceStore(path("browsingMemory"));
  const machineAlertStore = new MachineAlertPreferenceStore(path("machineAlerts"));
  const promptCacheTtl = new PromptCacheTtlPreferenceStore(path("promptCacheTtl"));
  const claudeUserSetupStore = createClaudeUserSetupPreferenceStore(path("claudeUserSetup"));
  const claudeChromeStore = createClaudeChromePreferenceStore(path("claudeChrome"));
  const advancedFeaturesStore = createAdvancedFeaturesPreferenceStore(path("advancedFeatures"));
  const browserSwitchStore = createBrowserSwitchPreferenceStore(path("browserSwitch"));
  const browserTabLimitStore = createBrowserTabLimitPreferenceStore(path("browserTabLimit"));
  const cacheExpiryCompactionStore = createCacheExpiryCompactionPreferenceStore(path("cacheExpiryCompaction"));
  const projectScaffoldStore = createProjectScaffoldPreferenceStore(path("projectScaffold"));
  const claudeCompactWindowStore = createClaudeCompactWindowPreferenceStore(path("claudeCompactWindow"));
  const providerEnvironmentStore = createProviderEnvironmentPreferenceStore(path("providerEnvironment"));
  const providerInstanceStore = createProviderInstancePreferenceStore(path("providerInstances"));
  const serverAudit = new ServerAuditStore(path("serverAudit"));
  const agentAccess = new AgentAccessStore(path("agentAccess"), {
    audit: (serverId, before, after, actor) =>
      serverAudit.recordAgentAccess(serverId, actor, before, after, () => serverAuditNames(members(), state.agents)),
  });
  const modelNames = new ModelNames({ path: path("modelNames"), modelsChanged: notify });
  const modelVisibility = new ModelVisibility({
    path: path("modelVisibility"),
    catalog: { lookup: () => Effect.succeed(new Map()) } as never,
    listModels: () => state.models as never,
    listAgents: () => state.agents as never,
    customEndpoints: () => [],
    modelsChanged: notify,
    names: modelNames,
  });
  for (const loading of [
    serverTimezone.load(),
    signalHome.load(),
    hostTurnLimits.load(),
    serverPersonality.load(),
    agentMemoryLimitStore.load(),
    memoryReview.load(),
    skillLearning.load(),
    browsingMemory.load(),
    machineAlertStore.load(),
    promptCacheTtl.load(),
    claudeUserSetupStore.load(),
    claudeChromeStore.load(),
    advancedFeaturesStore.load(),
    browserSwitchStore.load(),
    browserTabLimitStore.load(),
    cacheExpiryCompactionStore.load(),
    projectScaffoldStore.load(),
    claudeCompactWindowStore.load(),
    providerEnvironmentStore.load(),
    providerInstanceStore.load(),
    serverAudit.load(),
    agentAccess.load(),
    modelNames.load(),
    modelVisibility.load(),
  ] as Effect.Effect<unknown, unknown>[])
    await Effect.runPromise(loading as Effect.Effect<unknown>);

  browsingMemory.onChange(({ enabled }) => {
    if (!enabled) note("clear");
  });
  serverPersonality.onChange(() => note("response_style_changed"));
  hostTurnLimits.onChange(() => note("turn_limits_changed"));
  let skillRevision = skillLearning.get().mode === "automatic";
  skillLearning.onChange(({ mode }) => {
    if ((mode === "automatic") === skillRevision) return;
    skillRevision = mode === "automatic";
    note("skill_revision_changed");
  });
  const agentMemoryLimit = reloadingAgentMemoryLimit(agentMemoryLimitStore, service);
  agentMemoryLimit.subscribe((preference) => note("event", "app:agent-memory-limit", preference));
  promptCacheTtl.onChange(notify);

  const secrets = new Map(Object.entries(state.secrets));
  const credentials = {
    secret: (name: string) => secrets.get(name) ?? null,
    setSecrets: (changes: readonly (readonly [string, string | null])[]) =>
      Effect.suspend(() => {
        note(
          "set_secrets",
          changes.map(([name, value]) => [name, value]),
        );
        if (state.secretsFailure === "too-large" && changes.some(([, value]) => value !== null))
          return Effect.fail(new CredentialStoreFailure({ cause: new CredentialFileTooLarge() }));
        for (const [name, value] of changes) {
          if (value === null) secrets.delete(name);
          else secrets.set(name, value);
        }
        return Effect.void;
      }),
  };
  const browser = {
    closeAll: () => Effect.sync(() => note("close_all")),
    applyAgentTabLimit: () => Effect.sync(() => note("apply_agent_tab_limit")),
  };
  const providerEnvironment = providerEnvironmentControl(providerEnvironmentStore, credentials as never, (provider) =>
    service.providerSpawnSettingsChanged(provider).pipe(Effect.tap(() => Effect.sync(notify))),
  );
  const providerInstances = providerInstanceControl(providerInstanceStore, credentials as never, () => ({
    exists: (provider, accountId) =>
      (service.getStatus().providers ?? []).some(
        (row) => row.id === provider && (row.accounts ?? []).some((account) => account.id === accountId),
      ),
    add: (provider, label) =>
      Effect.suspend(() => {
        note("add_provider_instance", provider, label);
        const added = state.addedInstance;
        if (isFailure(added))
          return Effect.fail(
            new AgentLifecycleFailed({ operation: "addProviderInstance", cause: failure(added.__error) }),
          );
        const row = state.providers.find((entry) => entry.id === provider);
        if (row) row.accounts = [...(row.accounts ?? []), { id: added }];
        return Effect.succeed(added);
      }),
    changed: (provider, accountId) =>
      Effect.sync(() => note("provider_instance_changed", provider, accountId)).pipe(
        Effect.tap(() => Effect.sync(notify)),
      ),
  }));
  const machineAlerts = new MachineAlertMonitor({
    read: () => Effect.die("unused"),
    display: () => Effect.die("unused"),
    store: machineAlertStore,
    members: () => members() as never,
    onError: () => undefined,
  });
  const host = {
    updateIdentity: (input: unknown) =>
      Effect.suspend(() => {
        note("update_identity", plain(input));
        return isFailure(state.hostStatus)
          ? Effect.fail({ cause: failure(state.hostStatus.__error) })
          : Effect.succeed(state.hostStatus);
      }),
    rotateIdentityKey: () =>
      Effect.suspend(() => {
        note("rotate_identity_key");
        return state.rotateKeyError ? Effect.fail({ cause: failure(state.rotateKeyError) }) : Effect.void;
      }),
  };
  const remoteServers = {
    list: () => state.servers,
    supportsCapability: (serverId: string, capability: string) =>
      (state.capabilities[serverId] ?? []).includes(capability),
    request: (serverId: string, route: string, decoder: (value: unknown) => unknown, init: { body?: unknown }) =>
      Effect.suspend(() => {
        note("request", serverId, route, plain(init?.body ?? null));
        const answer = state.answers[`${serverId} ${route}`];
        if (answer === undefined)
          return Effect.fail({ cause: failure({ message: "No answer.", reference: "code/no_answer" }) });
        if (isFailure(answer)) return Effect.fail({ cause: failure(answer.__error) });
        try {
          return Effect.succeed(decoder(answer));
        } catch {
          return Effect.fail({
            cause: failure({
              message: "The host returned data that this app could not safely use.",
              reference: "code/protocol_error",
            }),
          });
        }
      }),
    refreshIdentity: (serverId: string) =>
      Effect.suspend(() => {
        note("refresh_identity", serverId);
        const answer = state.refreshIdentity;
        return isFailure(answer) ? Effect.fail({ cause: failure(answer.__error) }) : Effect.succeed(answer);
      }),
    applyAppearance: (serverId: string, appearance: unknown) =>
      Effect.suspend(() => {
        note("apply_appearance", serverId, plain(appearance));
        const answer = state.applyAppearance;
        return isFailure(answer) ? Effect.fail({ cause: failure(answer.__error) }) : Effect.succeed(answer);
      }),
  };
  return hostAdminIpcHandlers({
    host: host as never,
    remoteServers: remoteServers as never,
    serverTimezone,
    voiceModel,
    signalHome,
    hostTurnLimits,
    serverPersonality,
    agentMemoryLimit,
    memoryReview,
    skillLearning,
    browsingMemory,
    machineAlerts,
    promptCacheTtl,
    claudeUserSetup: claudeUserSetupControl(claudeUserSetupStore, notify),
    claudeChrome: claudeChromeControl(claudeChromeStore, notify),
    cacheExpiryCompaction: cacheExpiryCompactionControl(cacheExpiryCompactionStore),
    projectScaffold: projectScaffoldControl(projectScaffoldStore),
    advancedFeatures: advancedFeaturesControl(advancedFeaturesStore),
    browserSwitch: browserSwitchControl(browserSwitchStore, browser as never),
    browserTabLimit: browserTabLimitControl(browserTabLimitStore, browser as never),
    claudeCompactWindow: claudeCompactWindowControl(claudeCompactWindowStore, notify),
    providerEnvironment,
    providerInstances,
    modelVisibility,
    agentAccess,
    serverAudit,
    localServerId: () => state.teamServerId ?? undefined,
    localAgentIds: () => state.agents.map((agent) => agent.id),
    localOwner: () => {
      const owner = members().find((member) => member.role === "owner");
      return owner ? memberAuditName(owner as never) : null;
    },
  });
}

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gu;
const ISO = /\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z/gu;

/** The data folder, ids and times of this run in the same form in both apps. */
function normalize(value: unknown, folder: string, ids: string[], started: number): unknown {
  const text = JSON.stringify(value ?? null)
    .split(folder)
    .join("<data>")
    .replace(UUID, (id) => {
      if (!ids.includes(id)) ids.push(id);
      return `$id${ids.indexOf(id)}`;
    })
    .replace(ISO, (time) => (Date.parse(time) >= started - 1000 ? "<now>" : time));
  return JSON.parse(text);
}

async function call(channel: string, params: unknown): Promise<Record<string, unknown>> {
  const handler = handlers.get(channel);
  if (!handler) throw new Error(`No handler for ${channel}.`);
  try {
    const result = await handler(TRUSTED_EVENT, revive(params));
    return { result: result === undefined ? null : plain(result) };
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return { error: { message, reference: errorReference(error) } };
  }
}

const records: unknown[] = [];
for (const testCase of CASES as Case[]) {
  const folder = mkdtempSync(join(tmpdir(), "host-admin-record-"));
  const started = Date.now();
  const ids: string[] = [];
  for (const [name, text] of Object.entries(testCase.files ?? {})) writeFileSync(join(folder, name), text);
  const state = structuredClone(testCase.state) as State;
  let calls: unknown[][] = [];
  handlers.clear();
  registerIpcGroup("hostAdmin", (await services(folder, state, (...entry) => calls.push(entry))).hostAdmin);
  if (testCase.readOnly) chmodSync(folder, 0o500);
  const steps: unknown[] = [];
  for (const step of testCase.steps) {
    calls = [];
    const outcome = await call(step.channel, step.params);
    steps.push({ ...step, ...(normalize({ ...outcome, calls }, folder, ids, started) as object) });
  }
  chmodSync(folder, 0o700);
  const files: Record<string, string> = {};
  for (const name of readdirSync(folder).sort()) files[name] = readFileSync(join(folder, name), "utf8");
  const { files: inputFiles, ...rest } = testCase;
  records.push({ ...rest, inputFiles: inputFiles ?? {}, steps, files: normalize(files, folder, ids, started) });
  rmSync(folder, { recursive: true, force: true });
}

const memberAudits = MEMBER_AUDIT_CASES.map(({ before, after }) => ({
  before,
  after,
  changes: memberAuditChanges(before as never, after as never).map(({ change, at }) => ({
    change,
    at: at ? at.toISOString() : null,
  })),
}));
writeFileSync(
  resolve(import.meta.dir, "../tests/fixtures/member-audit-cases.json"),
  `${JSON.stringify(memberAudits, null, 2)}\n`,
);

const out = resolve(import.meta.dir, "../tests/fixtures/host-admin-cases.json");
writeFileSync(out, `${JSON.stringify(records, null, 2)}\n`);
console.log(`${records.length} cases -> ${out}`);
