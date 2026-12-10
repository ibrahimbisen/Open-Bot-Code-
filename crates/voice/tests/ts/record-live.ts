// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records tests/fixtures/ts-live.json from the REAL live voice handlers of src/main/ipc/voice-handlers.ts
// (`voice:start-live`, `voice:stop-live`, `voice:keep-recording`), called as Electron calls them (ipcMain.handle,
// sender check, payload decoder, `withReference`), with the real SpeechPreferenceStore on a temp file. The agent
// service and the remote servers are fakes that log their calls and give scripted answers; windows are fake
// WebContents. After each step the case records the state of every call (pending, resolved, rejected), the new
// service and server calls, and the new `voice:live-event` events. tests/live_parity.rs replays the steps against the
// Rust `LiveVoice`. Run from the repo root:
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun --preload ./crates/voice/tests/ts/voice-b-electron-stub.ts \
//     crates/voice/tests/ts/record-live.ts
import { EventEmitter } from "node:events";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Effect } from "effect";
import { errorReference } from "../../../../packages/user-errors/src/reference";
import { voiceIpcHandlers } from "../../../../src/main/ipc/voice-handlers";
import { SpeechPreferenceStore } from "../../../../src/main/speech-preference-store";

const fixtures = resolve(import.meta.dir, "../fixtures");
const handlers = (globalThis as any).__voiceBHandlers as Map<string, (event: unknown, payload: unknown) => unknown>;
const TRUSTED_URL = "codebot-app://app/index.html";
const UNSAFE_DATA = "The host returned data that this app could not safely use.";

/** A scripted answer: a value, an error (message, reference), or `wait` (settled by a later `resolve` step). */
type Answer = { value: unknown } | { error: { message: string; reference?: string } } | { wait: true };

interface LiveCase {
  name: string;
  /** The speech settings file (`speech-preference.json`), or null for none. */
  speech: Record<string, unknown> | null;
  /** `supportsCapability(serverId, "live-voice-v1")` per server; false when missing. */
  capabilities?: Record<string, boolean>;
  /** Answers of `startLiveVoice`, in order. */
  starts?: Answer[];
  /** Answers of `stopLiveVoice`, in order; then success. */
  stops?: Answer[];
  /** Answers of `prepareVoiceRecording`, in order. */
  prepared?: Answer[];
  /** Answers of `remoteServers.request` per route, in order; a stop route answers `{}` when none is left. */
  remote?: Record<string, Answer[]>;
  steps: Step[];
}

type Step =
  | { start: unknown; sender?: string }
  | { stop: unknown; sender?: string }
  | { keep: unknown }
  | { resolve: number; with: Answer }
  | { destroy: string }
  | { gone: string }
  | { navigate: string; main: boolean; same: boolean }
  | { remoteEvent: [string, unknown] }
  | { changed: unknown };

const ON = { version: 1, readReplies: false, voice: "F1", codexLive: true };
const START = (agentId = "agent-1", serverId = "local", sdp = "v=0 offer") => ({ serverId, payload: { agentId, sdp } });
const SESSION = (sessionId: string) => ({ value: { sessionId, sdp: `v=0 answer ${sessionId}` } });
const REMOTE_START = "/v1/live-voice/start";
const REMOTE_STOP = "/v1/live-voice/stop";
const WEBM = (length: number) => ({ $bytes: [0x1a, 0x45, 0xdf, 0xa3, ...Array.from({ length: length - 4 }, (_, i) => i % 256)] });

const CASES: LiveCase[] = [
  { name: "live voice off", speech: { ...ON, codexLive: false }, steps: [{ start: START() }] },
  { name: "no settings file", speech: null, steps: [{ start: START() }] },
  {
    name: "a bad settings file keeps the defaults",
    speech: { version: 1, readReplies: "yes", voice: "F1", codexLive: true },
    steps: [{ start: START() }],
  },
  {
    name: "inputs are checked first",
    speech: { ...ON, codexLive: false },
    steps: [
      { start: null },
      { start: { payload: { agentId: "a", sdp: "s" } } },
      { start: { serverId: "", payload: { agentId: "a", sdp: "s" } } },
      { start: { serverId: "local" } },
      { start: { serverId: "local", payload: { agentId: "", sdp: "s" } } },
      { start: { serverId: "local", payload: { agentId: "a", sdp: 5 } } },
      { start: START("a", "local", "x".repeat(65_537)) },
      { start: START("a", "local", "x".repeat(65_536)) },
      { stop: null },
      { stop: { sessionId: "" } },
      { stop: { sessionId: 3 } },
      { keep: null },
      { keep: { audio: "text" } },
      { keep: { audio: { $bytes: [0x1a, 0x45, 0xdf, 0xa3] } } },
      { keep: { audio: { $bytes: [0x1a, 0x45, 0xdf, 0xa4, 0] } } },
    ],
  },
  {
    name: "a local session starts and stops",
    speech: ON,
    starts: [SESSION("s1")],
    steps: [{ start: START(), sender: "w1" }, { stop: { sessionId: "s1" }, sender: "w1" }, { destroy: "w1" }],
  },
  {
    name: "the chosen live voice",
    speech: { ...ON, codexLiveVoice: "maple", voice: "M2" },
    starts: [SESSION("s1")],
    steps: [{ start: START("agent-9", "local", "v=0 x") }],
  },
  {
    name: "a male speech voice picks cove",
    speech: { ...ON, voice: "M3" },
    starts: [SESSION("s1")],
    steps: [{ start: START() }],
  },
  {
    name: "an ElevenLabs voice",
    speech: { ...ON, modelId: "elevenlabs-v3", elevenLabsVoice: "george" },
    starts: [SESSION("s1")],
    steps: [{ start: START() }],
  },
  {
    name: "an xAI voice without a live voice",
    speech: { ...ON, modelId: "xai-tts", xaiVoice: "sal" },
    starts: [SESSION("s1")],
    steps: [{ start: START() }],
  },
  {
    name: "an unknown live voice in the file",
    speech: { ...ON, codexLiveVoice: "nobody", voice: "F4" },
    starts: [SESSION("s1")],
    steps: [{ start: START() }],
  },
  {
    name: "a local start fails",
    speech: ON,
    starts: [{ error: { message: "The agent is busy.", reference: "agent/busy" } }, { error: { message: "No reference." } }],
    steps: [{ start: START() }, { start: START() }, { navigate: "main", main: true, same: false }],
  },
  {
    name: "a server without live voice",
    speech: ON,
    capabilities: { other: true },
    steps: [{ start: START("agent-1", "srv1") }],
  },
  {
    name: "a remote session",
    speech: { ...ON, codexLiveVoice: "cove" },
    capabilities: { srv1: true },
    remote: { [REMOTE_START]: [{ value: { sessionId: "r1", sdp: "v=0 remote", extra: true } }] },
    steps: [
      { start: START("agent-2", "srv1"), sender: "w1" },
      {
        remoteEvent: [
          "srv1",
          { type: "live-voice", kind: "transcript", sessionId: "r1", role: "assistant", text: "Hallo", final: false },
        ],
      },
      { remoteEvent: ["srv1", { type: "live-voice", kind: "transcript", sessionId: "r1", role: "user", text: "Hi", final: true }] },
      { stop: { sessionId: "r1" }, sender: "w1" },
      { stop: { sessionId: "r1" }, sender: "w1" },
    ],
  },
  {
    name: "a remote session without a live voice name",
    speech: { ...ON, modelId: "xai-tts", xaiVoice: "sal" },
    capabilities: { srv1: true },
    remote: { [REMOTE_START]: [{ value: { sessionId: "r1", sdp: "v=0 remote" } }] },
    steps: [{ start: START("agent-2", "srv1") }],
  },
  {
    name: "a remote answer that is not a session",
    speech: ON,
    capabilities: { srv1: true },
    remote: {
      [REMOTE_START]: [
        { value: { sessionId: "", sdp: "v=0" } },
        { value: { sessionId: "r1", sdp: "x".repeat(65_537) } },
        { value: ["r1"] },
        { error: { message: "The server is offline.", reference: "remote/offline" } },
      ],
    },
    steps: [
      { start: START("a", "srv1") },
      { start: START("a", "srv1") },
      { start: START("a", "srv1") },
      { start: START("a", "srv1") },
      { changed: [] },
    ],
  },
  {
    name: "an ended remote session is forgotten",
    speech: ON,
    capabilities: { srv1: true },
    remote: { [REMOTE_START]: [SESSION("r1")] },
    steps: [
      { start: START("a", "srv1"), sender: "w1" },
      { remoteEvent: ["srv1", { type: "live-voice", kind: "ended", sessionId: "r1", error: "The agent stopped." }] },
      { changed: [] },
      { stop: { sessionId: "r1" }, sender: "w1" },
    ],
  },
  {
    name: "sessions of servers that go offline end",
    speech: ON,
    capabilities: { srv1: true, srv2: true },
    remote: {
      [REMOTE_START]: [SESSION("r1"), SESSION("r2"), SESSION("r3")],
      [REMOTE_STOP]: [{ error: { message: "Gone." } }],
    },
    steps: [
      { start: START("a", "srv1"), sender: "w1" },
      { start: START("b", "srv2"), sender: "w1" },
      { start: START("c", "srv1"), sender: "w2" },
      { changed: [{ id: "srv1", state: "online" }, { id: "srv2", state: "connecting" }] },
      { changed: [{ id: "srv1", state: "online" }] },
      { changed: [{ id: "srv2", state: "online" }] },
      { destroy: "w1" },
      { destroy: "w2" },
    ],
  },
  {
    name: "windows stop their sessions",
    speech: ON,
    starts: [SESSION("s1"), SESSION("s2"), SESSION("s3"), SESSION("s4"), SESSION("s5")],
    steps: [
      { start: START("a"), sender: "w1" },
      { start: START("b"), sender: "w1" },
      { start: START("c"), sender: "w2" },
      { navigate: "w1", main: false, same: false },
      { navigate: "w1", main: true, same: true },
      { navigate: "w1", main: true, same: false },
      { navigate: "w1", main: true, same: false },
      { start: START("d"), sender: "w1" },
      { gone: "w1" },
      { start: START("e"), sender: "w1" },
      { stop: { sessionId: "s5" }, sender: "w2" },
      { destroy: "w1" },
      { destroy: "w2" },
    ],
  },
  {
    name: "a window closed during a local start",
    speech: ON,
    starts: [{ wait: true }, { wait: true }],
    stops: [{ wait: true }],
    steps: [
      { start: START("a"), sender: "w1" },
      { start: START("b"), sender: "w2" },
      { destroy: "w1" },
      { resolve: 0, with: SESSION("s1") },
      { resolve: 2, with: { value: undefined } },
      { navigate: "w2", main: true, same: false },
      { resolve: 1, with: SESSION("s2") },
      { destroy: "w2" },
    ],
  },
  {
    name: "a failed stop after a closed window",
    speech: ON,
    starts: [{ wait: true }],
    stops: [{ error: { message: "Could not stop.", reference: "agent/stop" } }],
    steps: [{ start: START("a"), sender: "w1" }, { destroy: "w1" }, { resolve: 0, with: SESSION("s1") }],
  },
  {
    name: "a window closed during a remote start",
    speech: ON,
    capabilities: { srv1: true },
    remote: { [REMOTE_START]: [{ wait: true }] },
    steps: [
      { start: START("a", "srv1"), sender: "w1" },
      { destroy: "w1" },
      { resolve: 0, with: SESSION("r1") },
      { changed: [] },
    ],
  },
  {
    name: "stop failures reach the window",
    speech: ON,
    capabilities: { srv1: true },
    starts: [SESSION("s1")],
    stops: [{ error: { message: "The session is gone.", reference: "agent/gone" } }],
    remote: { [REMOTE_START]: [SESSION("r1")], [REMOTE_STOP]: [{ error: { message: "Timed out." } }] },
    steps: [
      { start: START("a"), sender: "w1" },
      { stop: { sessionId: "s1" }, sender: "w1" },
      { start: START("a", "srv1"), sender: "w1" },
      { stop: { sessionId: "r1" }, sender: "w1" },
      { stop: { sessionId: "unknown" }, sender: "w1" },
    ],
  },
  {
    name: "another window stops a session",
    speech: ON,
    starts: [SESSION("s1")],
    steps: [{ start: START("a"), sender: "w1" }, { stop: { sessionId: "s1" }, sender: "w2" }, { destroy: "w1" }],
  },
  {
    name: "the same session twice",
    speech: ON,
    capabilities: { srv1: true },
    starts: [SESSION("s1"), SESSION("s1")],
    remote: { [REMOTE_START]: [SESSION("r1"), SESSION("r1")] },
    steps: [
      { start: START("a"), sender: "w1" },
      { start: START("a"), sender: "w1" },
      { start: START("a", "srv1"), sender: "w1" },
      { start: START("a", "srv1"), sender: "w1" },
      { destroy: "w1" },
    ],
  },
  {
    name: "a remote server that refuses a session also gets the local stop",
    speech: ON,
    capabilities: { srv1: true },
    remote: { [REMOTE_START]: [SESSION("s1")] },
    starts: [SESSION("s1")],
    steps: [
      { start: START("a"), sender: "w1" },
      { start: START("a", "srv1"), sender: "w2" },
      { destroy: "w1" },
      { destroy: "w2" },
    ],
  },
  {
    name: "keeping a recording",
    speech: ON,
    prepared: [
      { value: [{ id: "d1", name: "Voice recording.webm", kind: "file", size: 9 }, { id: "d2" }] },
      { value: [] },
      { value: [null] },
      { value: [0] },
      { error: { message: "No space left.", reference: "errno/ENOSPC" } },
    ],
    steps: [
      { keep: { audio: WEBM(9) } },
      { keep: { audio: WEBM(5) } },
      { keep: { audio: WEBM(6) } },
      { keep: { audio: WEBM(7) } },
      { keep: { audio: WEBM(8) } },
    ],
  },
];

function failure(error: unknown) {
  const cause = error instanceof Error && error.cause !== undefined ? error.cause : error;
  return {
    error: error instanceof Error ? error.message : String(error),
    reference: errorReference(error) ?? errorReference(cause) ?? null,
  };
}

function toWire(value: unknown): unknown {
  if (value instanceof Uint8Array) return { $bytes: Buffer.from(value).toString("base64") };
  if (Array.isArray(value)) return value.map(toWire);
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, toWire(item)]));
  return value;
}

/** The fixture input as the renderer sends it: `{ $bytes: [..] }` becomes a Uint8Array. */
function fromFixture(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(fromFixture);
  if (value && typeof value === "object") {
    const record = value as Record<string, unknown>;
    if (Array.isArray(record.$bytes)) return new Uint8Array(record.$bytes as number[]);
    return Object.fromEntries(Object.entries(record).map(([key, item]) => [key, fromFixture(item)]));
  }
  return value;
}

function errorOf({ message, reference }: { message: string; reference?: string }) {
  return reference ? Object.assign(new Error(message), { reference }) : new Error(message);
}

class FakeWindow extends EventEmitter {
  destroyed = false;
  isDestroyed() {
    return this.destroyed;
  }
}

interface Watched {
  state: "pending" | "resolved" | "rejected";
  value?: unknown;
  error?: unknown;
}

function watch(promise: Promise<unknown>): Watched {
  const watched: Watched = { state: "pending" };
  promise.then(
    (value) => {
      watched.state = "resolved";
      watched.value = value;
    },
    (error) => {
      watched.state = "rejected";
      watched.error = error;
    },
  );
  return watched;
}

function stateOf(watched: Watched) {
  if (watched.state === "pending") return { state: "pending" };
  if (watched.state === "resolved") return { state: "resolved", value: toWire(watched.value ?? null) };
  return { state: "rejected", ...failure(watched.error) };
}

const settle = async () => {
  for (let index = 0; index < 20; index += 1) await new Promise((done) => setImmediate(done));
};

async function recordCase(test: LiveCase) {
  const scratch = mkdtempSync(join(tmpdir(), "voice-live-record-"));
  try {
    const path = join(scratch, "speech-preference.json");
    if (test.speech) writeFileSync(path, `${JSON.stringify(test.speech)}\n`);
    const speechStore = new SpeechPreferenceStore(path);
    await Effect.runPromise(speechStore.load());
    const waiting: ((answer: Answer) => void)[] = [];
    const answer = (queue: Answer[] | undefined, fallback: Answer): Effect.Effect<any, { cause: unknown }> => {
      const next = queue?.shift() ?? fallback;
      const settled = (given: Answer): Effect.Effect<any, { cause: unknown }> =>
        "error" in given ? Effect.fail({ cause: errorOf(given.error) }) : Effect.succeed("value" in given ? given.value : undefined);
      if (!("wait" in next)) return settled(next);
      let release: (given: Answer) => void = () => undefined;
      const later = new Promise<Answer>((done) => {
        release = done;
      });
      waiting.push((given) => release(given));
      return Effect.promise(() => later).pipe(Effect.flatMap(settled));
    };
    const serviceLog: unknown[] = [];
    const remoteLog: unknown[] = [];
    const events: unknown[] = [];
    const listeners = new Map<string, ((...args: any[]) => void)[]>();
    const starts = [...(test.starts ?? [])];
    const stops = [...(test.stops ?? [])];
    const prepared = [...(test.prepared ?? [])];
    const remote = Object.fromEntries(Object.entries(test.remote ?? {}).map(([route, answers]) => [route, [...answers]]));
    const service = {
      startLiveVoice: (...args: unknown[]) => {
        serviceLog.push({ startLiveVoice: { input: args[0], voice: args[1] ?? null, arguments: args.length } });
        return answer(starts, { error: { message: "No scripted start." } });
      },
      stopLiveVoice: (...args: unknown[]) => {
        serviceLog.push({ stopLiveVoice: { sessionId: args[0], arguments: args.length } });
        return answer(stops, { value: undefined });
      },
      prepareVoiceRecording: (audio: Uint8Array) => {
        serviceLog.push({ prepareVoiceRecording: { bytes: audio.byteLength } });
        return answer(prepared, { error: { message: "No scripted recording." } });
      },
    };
    const remoteServers = {
      supportsCapability: (serverId: string, capability: string) => {
        remoteLog.push({ supportsCapability: [serverId, capability] });
        return test.capabilities?.[serverId] === true;
      },
      request: (serverId: string, path: string, decoder: (value: unknown) => unknown, init: unknown) => {
        remoteLog.push({ request: { serverId, path, init } });
        return answer(remote[path], path === REMOTE_STOP ? { value: {} } : { error: { message: "No scripted request." } }).pipe(
          Effect.flatMap((value) =>
            Effect.try({
              try: () => decoder(value),
              catch: () => ({ cause: Object.assign(new Error(UNSAFE_DATA), { reference: "code/protocol_error" }) }),
            }),
          ),
        );
      },
      on: (name: string, listener: (...args: any[]) => void) => {
        listeners.set(name, [...(listeners.get(name) ?? []), listener]);
      },
    };
    const group = voiceIpcHandlers({
      voice: {} as never,
      speech: { getSettings: () => speechStore.get() } as never,
      server: {} as never,
      service: service as never,
      remoteServers: remoteServers as never,
      forwardLiveEvent: (event) => events.push(event),
    });
    handlers.clear();
    (group.voice.startLive as any)("voice:start-live");
    (group.voice.stopLive as any)("voice:stop-live");
    (group.voice.keepRecording as any)("voice:keep-recording");
    const windows = new Map<string, FakeWindow>();
    const windowOf = (name: string) => {
      if (!windows.has(name)) windows.set(name, new FakeWindow());
      return windows.get(name) as FakeWindow;
    };
    const invoke = (channel: string, sender: string, payload: unknown) => {
      const call = handlers.get(channel);
      if (!call) throw new Error(`no handler for ${channel}`);
      return watch(
        Promise.resolve().then(() => call({ sender: windowOf(sender), senderFrame: { url: TRUSTED_URL } }, fromFixture(payload))),
      );
    };
    const calls: Watched[] = [];
    const after = [];
    let seenService = 0;
    let seenRemote = 0;
    let seenEvents = 0;
    for (const step of test.steps) {
      const first = calls.length;
      if ("start" in step) calls.push(invoke("voice:start-live", step.sender ?? "main", step.start));
      if ("stop" in step) calls.push(invoke("voice:stop-live", step.sender ?? "main", step.stop));
      if ("keep" in step) calls.push(invoke("voice:keep-recording", "main", step.keep));
      if ("resolve" in step) waiting[step.resolve]?.(step.with);
      if ("destroy" in step) {
        const window = windowOf(step.destroy);
        window.destroyed = true;
        window.emit("destroyed");
      }
      if ("gone" in step) windowOf(step.gone).emit("render-process-gone", {}, { reason: "crashed" });
      if ("navigate" in step)
        windowOf(step.navigate).emit("did-start-navigation", { isMainFrame: step.main, isSameDocument: step.same });
      if ("remoteEvent" in step) for (const listener of listeners.get("liveVoice") ?? []) listener(...step.remoteEvent);
      if ("changed" in step) for (const listener of listeners.get("changed") ?? []) listener(step.changed);
      await settle();
      after.push({
        calls: calls.map((watched, index) => (index >= first || watched.state !== "pending" ? stateOf(watched) : null)),
        service: serviceLog.slice(seenService),
        remote: remoteLog.slice(seenRemote),
        events: events.slice(seenEvents),
      });
      seenService = serviceLog.length;
      seenRemote = remoteLog.length;
      seenEvents = events.length;
    }
    return JSON.parse(JSON.stringify({ name: test.name, speech: test.speech, capabilities: test.capabilities ?? {}, starts: test.starts ?? [], stops: test.stops ?? [], prepared: test.prepared ?? [], remote: test.remote ?? {}, steps: test.steps, after }));
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

const recorded = [];
for (const test of CASES) recorded.push(await recordCase(test));
writeFileSync(resolve(fixtures, "ts-live.json"), `${JSON.stringify({ cases: recorded }, null, 1)}\n`);
console.log(`recorded ${recorded.length} live voice cases`);
process.exit(0);
