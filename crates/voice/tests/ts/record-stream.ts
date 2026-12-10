// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records tests/fixtures/ts-stream.json from the REAL TypeScript code (VOICE-B):
// - `session`: ScribeRealtimeSession (src/main/voice-cloud-stream.ts) on a fake socket and a fake clock.
// - `service`: the stream part of VoiceTranscriptionService (startStream, appendStream, finishStream, cancelStream and
//   the streamTranscript event) on fake sockets.
// Each case is a list of steps; after each step it records what the socket got (frames, closes), the promises
// (ready, start, finish), the text events and the errors (text and errorReference). tests/stream_parity.rs replays
// the steps against the Rust port with tokio's paused clock. No network, no real key. Run from the repo root:
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/voice/tests/ts/record-stream.ts
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { Effect } from "effect";
import { errorReference } from "../../../../packages/user-errors/src/reference";
import { ScribeRealtimeSession } from "../../../../src/main/voice-cloud-stream";
import { VoiceTranscriptionService } from "../../../../src/main/voice-transcription-service";

const fixtures = resolve(import.meta.dir, "../fixtures");

// A fake clock for the session timers (1.5 s and more). Short delays (the Effect scheduler) run on the real clock.
const realSetTimeout = globalThis.setTimeout;
const realClearTimeout = globalThis.clearTimeout;
let now = 0;
let nextTimer = 1;
const timers = new Map<number, { at: number; run: () => void }>();
globalThis.setTimeout = ((run: () => void, ms?: number, ...args: unknown[]) => {
  if ((ms ?? 0) < 1000) return realSetTimeout(run, ms, ...args);
  const id = nextTimer++;
  timers.set(id, { at: now + (ms ?? 0), run });
  return { fake: id, unref() {}, ref() {}, hasRef: () => true };
}) as typeof setTimeout;
globalThis.clearTimeout = ((handle: unknown) => {
  if (handle && typeof handle === "object" && "fake" in handle) timers.delete((handle as { fake: number }).fake);
  else realClearTimeout(handle as Parameters<typeof clearTimeout>[0]);
}) as typeof clearTimeout;

const settle = async () => {
  for (let round = 0; round < 6; round += 1) await new Promise((done) => setImmediate(done));
};

async function advance(ms: number): Promise<void> {
  const target = now + ms;
  for (;;) {
    let next: [number, { at: number; run: () => void }] | null = null;
    for (const entry of timers) if (entry[1].at <= target && (!next || entry[1].at < next[1].at)) next = entry;
    if (!next) break;
    timers.delete(next[0]);
    now = next[1].at;
    next[1].run();
    await settle();
  }
  now = target;
}

function failure(error: unknown) {
  return { error: error instanceof Error ? error.message : String(error), reference: errorReference(error) ?? null };
}

const audio = (length: number) => Uint8Array.from({ length }, (_, index) => index % 251);

class FakeSocket {
  sent: string[] = [];
  closes = 0;
  constructor(
    readonly url: string,
    readonly apiKey: string,
    readonly events: { onMessage(text: string): void; onRejected(status: number): void; onClose(): void },
  ) {}
  send(text: string) {
    this.sent.push(text);
  }
  close() {
    this.closes += 1;
  }
}

type Step = Record<string, unknown>;

type Watched =
  | { state: "pending" }
  | { state: "resolved"; value: unknown }
  | ({ state: "rejected" } & ReturnType<typeof failure>);

function watch(promise: Promise<unknown>, map: (value: unknown) => unknown = (value) => value): { current: Watched } {
  const holder: { current: Watched } = { current: { state: "pending" } };
  promise.then(
    (value) => {
      holder.current = { state: "resolved", value: map(value) };
    },
    (error) => {
      holder.current = { state: "rejected", ...failure(error) };
    },
  );
  return holder;
}

const SESSION_CASES: { name: string; steps: Step[] }[] = [
  {
    name: "happy path",
    steps: [
      { message: '{"message_type":"session_started","session_id":"s1"}' },
      { append: 3200 },
      { message: '{"message_type":"partial_transcript","text":"hello"}' },
      { message: '{"message_type":"committed_transcript","text":"hello world"}' },
      { message: '{"message_type":"partial_transcript","text":"next"}' },
      { finish: true },
      { message: '{"message_type":"committed_transcript","text":"next."}' },
    ],
  },
  {
    name: "finish waits for the final segment",
    steps: [
      { message: '{"message_type":"session_started"}' },
      { message: '{"message_type":"partial_transcript","text":"abc"}' },
      { finish: true },
      { advance: 1500 },
      { message: '{"message_type":"partial_transcript","text":"abcd"}' },
      { advance: 9999 },
      { advance: 1 },
    ],
  },
  {
    name: "a quiet finish ends after 1.5 s",
    steps: [{ message: '{"message_type":"session_started"}' }, { finish: true }, { advance: 1499 }, { advance: 1 }],
  },
  {
    name: "throttled and silent finishes",
    steps: [
      { message: '{"message_type":"session_started"}' },
      { message: '{"message_type":"partial_transcript","text":"x"}' },
      { finish: true },
      { message: '{"message_type":"commit_throttled"}' },
      { append: 2 },
      { finish: true },
    ],
  },
  {
    name: "insufficient audio while finishing",
    steps: [
      { message: '{"message_type":"session_started"}' },
      { finish: true },
      { message: '{"message_type":"insufficient_audio_activity"}' },
    ],
  },
  {
    name: "insufficient audio while streaming fails",
    steps: [
      { message: '{"message_type":"session_started"}' },
      { message: '{"message_type":"insufficient_audio_activity"}' },
      { append: 4 },
    ],
  },
  {
    name: "a close while finishing keeps the text",
    steps: [
      { message: '{"message_type":"session_started"}' },
      { message: '{"message_type":"partial_transcript","text":"tail"}' },
      { finish: true },
      { close: true },
    ],
  },
  {
    name: "an error while finishing",
    steps: [
      { message: '{"message_type":"session_started"}' },
      { finish: true },
      { message: '{"message_type":"auth_error","error":"bad"}' },
    ],
  },
  { name: "open timeout", steps: [{ advance: 14999 }, { advance: 1 }, { append: 2 }, { finish: true }] },
  { name: "rejected 401", steps: [{ reject: 401 }, { close: true }] },
  { name: "rejected 403", steps: [{ reject: 403 }] },
  { name: "rejected 429", steps: [{ reject: 429 }] },
  { name: "rejected 500", steps: [{ reject: 500 }] },
  { name: "closed before the start", steps: [{ close: true }, { message: '{"message_type":"session_started"}' }] },
  { name: "invalid JSON", steps: [{ message: "not json" }] },
  { name: "a JSON array", steps: [{ message: "[1]" }] },
  { name: "no message type", steps: [{ message: '{"text":"x"}' }] },
  { name: "a number message type", steps: [{ message: '{"message_type":3}' }] },
  {
    name: "idle timeout",
    steps: [
      { message: '{"message_type":"session_started"}' },
      { advance: 10000 },
      { append: 0 },
      { advance: 14999 },
      { advance: 1 },
      { append: 2 },
      { finish: true },
      { cancel: true },
    ],
  },
  {
    name: "append before the start",
    steps: [{ append: 2 }, { finish: true }, { message: '{"message_type":"session_started"}' }, { append: 0 }],
  },
  { name: "cancel while opening", steps: [{ cancel: true }, { append: 2 }, { cancel: true }, { close: true }] },
  {
    name: "cancel while finishing",
    steps: [{ message: '{"message_type":"session_started"}' }, { finish: true }, { cancel: true }, { cancel: true }],
  },
  {
    name: "cancel while streaming",
    steps: [{ message: '{"message_type":"session_started"}' }, { cancel: true }, { finish: true }],
  },
  {
    name: "quota",
    steps: [{ message: '{"message_type":"session_started"}' }, { message: '{"message_type":"quota_exceeded"}' }],
  },
  {
    name: "rate limited",
    steps: [{ message: '{"message_type":"session_started"}' }, { message: '{"message_type":"rate_limited"}' }],
  },
  {
    name: "resource exhausted",
    steps: [{ message: '{"message_type":"session_started"}' }, { message: '{"message_type":"resource_exhausted"}' }],
  },
  {
    name: "terms",
    steps: [{ message: '{"message_type":"session_started"}' }, { message: '{"message_type":"unaccepted_terms"}' }],
  },
  {
    name: "an unknown type",
    steps: [{ message: '{"message_type":"session_started"}' }, { message: '{"message_type":"other_thing"}' }],
  },
  {
    name: "ignored messages",
    steps: [
      { message: '{"message_type":"session_started"}' },
      { message: '{"message_type":"warning","text":"w"}' },
      { message: '{"message_type":"committed_transcript_with_timestamps","text":"t"}' },
      { message: '{"message_type":"edited_transcript","text":"e"}' },
      { message: '{"message_type":"session_started"}' },
      { message: '{"message_type":"committed_transcript","text":7}' },
    ],
  },
  {
    name: "a partial without text",
    steps: [{ message: '{"message_type":"session_started"}' }, { message: '{"message_type":"partial_transcript"}' }],
  },
  {
    name: "segments in scripts without spaces",
    steps: [
      { message: '{"message_type":"session_started"}' },
      { message: '{"message_type":"committed_transcript","text":" 日本 "}' },
      { message: '{"message_type":"committed_transcript","text":"語"}' },
      { message: '{"message_type":"committed_transcript","text":"   "}' },
      { message: '{"message_type":"committed_transcript","text":"word"}' },
      { message: '{"message_type":"committed_transcript","text":"\\ud840\\udc00"}' },
      { message: '{"message_type":"partial_transcript","text":"かな"}' },
      { message: '{"message_type":"committed_transcript","text":"ไทย"}' },
    ],
  },
  {
    name: "text before the start is kept but not sent",
    steps: [
      { message: '{"message_type":"partial_transcript","text":"early"}' },
      { message: '{"message_type":"session_started"}' },
      { message: '{"message_type":"committed_transcript","text":"late"}' },
    ],
  },
  {
    name: "a close after a failure",
    steps: [
      { message: '{"message_type":"auth_error"}' },
      { close: true },
      { message: '{"message_type":"session_started"}' },
    ],
  },
];

async function recordSession(steps: Step[]) {
  now = 0;
  timers.clear();
  let socket: FakeSocket | null = null;
  const texts: string[] = [];
  const session = new ScribeRealtimeSession({
    url: "wss://scribe.test/realtime?x=1",
    apiKey: "key-1",
    open: (url, apiKey, events) => {
      socket = new FakeSocket(url, apiKey, events);
      return socket;
    },
    onText: (text) => texts.push(text),
  });
  const opened = socket as unknown as FakeSocket;
  const ready = watch(session.ready);
  let finish: { current: Watched } | null = null;
  const seen = { sent: 0, texts: 0 };
  const after = [];
  for (const step of steps) {
    let threw: unknown = null;
    if (typeof step.message === "string") opened.events.onMessage(step.message);
    if (typeof step.reject === "number") opened.events.onRejected(step.reject);
    if (step.close) opened.events.onClose();
    if (typeof step.append === "number") {
      try {
        session.append(audio(step.append));
      } catch (error) {
        threw = failure(error);
      }
    }
    if (step.finish) finish = watch(session.finish());
    if (step.cancel) session.cancel();
    if (typeof step.advance === "number") await advance(step.advance);
    await settle();
    after.push({
      sent: opened.sent.slice(seen.sent),
      closes: opened.closes,
      texts: texts.slice(seen.texts),
      text: session.text,
      ready: ready.current,
      finish: finish?.current ?? null,
      threw,
    });
    seen.sent = opened.sent.length;
    seen.texts = texts.length;
  }
  return { opened: { url: opened.url, apiKey: opened.apiKey }, after };
}

const SERVICE_CASES: {
  name: string;
  settings: { modelId: string; language: string };
  key: string | null;
  steps: Step[];
}[] = [
  {
    name: "a stream from start to finish",
    settings: { modelId: "elevenlabs-scribe-v2-realtime", language: "de" },
    key: "xi-key",
    steps: [
      { start: true },
      { socket: 0, message: '{"message_type":"session_started"}' },
      { append: { stream: 1, bytes: 3200 } },
      { socket: 0, message: '{"message_type":"partial_transcript","text":"hallo"}' },
      { append: { stream: 9, bytes: 2 } },
      { finish: 1 },
      { socket: 0, message: '{"message_type":"committed_transcript","text":"hallo welt"}' },
      { append: { stream: 1, bytes: 2 } },
      { finish: 1 },
      { cancel: 1 },
    ],
  },
  {
    name: "no key",
    settings: { modelId: "elevenlabs-scribe-v2-realtime", language: "automatic" },
    key: null,
    steps: [{ start: true }],
  },
  {
    name: "another model",
    settings: { modelId: "parakeet-tdt-0.6b-v3", language: "automatic" },
    key: "xi-key",
    steps: [{ start: true }],
  },
  {
    name: "a refused start",
    settings: { modelId: "elevenlabs-scribe-v2-realtime", language: "jw" },
    key: "xi-key",
    steps: [{ start: true }, { socket: 0, reject: 401 }, { append: { stream: 1, bytes: 2 } }],
  },
  {
    name: "a second start ends the first",
    settings: { modelId: "elevenlabs-scribe-v2-realtime", language: "automatic" },
    key: "xi-key",
    steps: [
      { start: true },
      { start: true },
      { socket: 1, message: '{"message_type":"session_started"}' },
      { socket: 0, message: '{"message_type":"session_started"}' },
      { socket: 1, message: '{"message_type":"partial_transcript","text":"two"}' },
      { cancel: 2 },
      { socket: 1, message: '{"message_type":"partial_transcript","text":"after"}' },
      { finish: 2 },
    ],
  },
  {
    name: "a stream that is too long",
    settings: { modelId: "elevenlabs-scribe-v2-realtime", language: "automatic" },
    key: "xi-key",
    steps: [
      { start: true },
      { socket: 0, message: '{"message_type":"session_started"}' },
      { appendMany: { stream: 1, bytes: 160000, times: 120 } },
      { append: { stream: 1, bytes: 2 } },
      { append: { stream: 1, bytes: 2 } },
    ],
  },
  {
    name: "a transcript that is too long",
    settings: { modelId: "elevenlabs-scribe-v2-realtime", language: "automatic" },
    key: "xi-key",
    steps: [
      { start: true },
      { socket: 0, message: '{"message_type":"session_started"}' },
      { finish: 1 },
      { socket: 0, message: JSON.stringify({ message_type: "committed_transcript", text: "a".repeat(100001) }) },
      { finish: 1 },
    ],
  },
  {
    name: "an idle stream fails at the next call",
    settings: { modelId: "elevenlabs-scribe-v2-realtime", language: "automatic" },
    key: "xi-key",
    steps: [
      { start: true },
      { socket: 0, message: '{"message_type":"session_started"}' },
      { advance: 15000 },
      { append: { stream: 1, bytes: 2 } },
      { finish: 1 },
      { append: { stream: 1, bytes: 2 } },
    ],
  },
];

function summarize(value: unknown): unknown {
  if (typeof value === "string" && value.length > 300) return { $length: value.length, $start: value.slice(0, 20) };
  return value;
}

async function recordService(
  name: string,
  settings: { modelId: string; language: string },
  key: string | null,
  steps: Step[],
) {
  now = 0;
  timers.clear();
  const sockets: FakeSocket[] = [];
  const service = new VoiceTranscriptionService({
    resourcesRoot: "/nonexistent",
    modelDirectories: {
      "parakeet-tdt-0.6b-v3": "/nonexistent/a",
      "parakeet-unified-en-0.6b": "/nonexistent/b",
      "bark-3.0-plus": "/nonexistent/c",
      "whisper-turbo": "/nonexistent/d",
      "cohere-transcribe-03-2026": "/nonexistent/e",
    },
    preferences: { get: () => ({ ...settings, saved: true }) } as never,
    apiKeys: { elevenlabs: { get: () => key }, groq: { get: () => null } } as never,
    spawnHost: () => {
      throw new Error("no host in this recorder");
    },
    openStreamSocket: (url, apiKey, events) => {
      const socket = new FakeSocket(url, apiKey, events);
      sockets.push(socket);
      return socket;
    },
  });
  // A stream is named by the number of its start (1 = the first `start` step); an unknown id (an event before its
  // start settled) takes the number of the latest start.
  const ids = new Map<string, number>();
  let starts = 0;
  const idOf = (id: string) => {
    if (!ids.has(id)) ids.set(id, starts);
    return ids.get(id) as number;
  };
  const events: unknown[] = [];
  service.on("streamTranscript", ({ streamId, text }) =>
    events.push({ stream: idOf(streamId), text: summarize(text) }),
  );
  const streamIds: string[] = [];
  const calls: { current: Watched }[] = [];
  const after = [];
  let seenEvents = 0;
  const seenSent: number[] = [];
  for (const step of steps) {
    const started = calls.length;
    if (step.start) {
      starts += 1;
      const number = starts;
      calls.push(
        watch(
          Effect.runPromise(Effect.result(service.startStream())).then((result: any) => {
            if (result._tag === "Failure") throw result.failure.cause;
            streamIds.push(result.success.streamId);
            ids.set(result.success.streamId, number);
            return { stream: number };
          }),
        ),
      );
    }
    const stream = (number: unknown) =>
      [...ids.entries()].find(([, value]) => value === number)?.[0] ?? `unknown-${number}`;
    const run = (effect: Effect.Effect<unknown, { cause: unknown }>, map = (value: unknown) => value) =>
      calls.push(
        watch(
          Effect.runPromise(Effect.result(effect)).then((result: any) => {
            if (result._tag === "Failure") throw result.failure.cause;
            return result.success;
          }),
          map,
        ),
      );
    const append = step.append as { stream: number; bytes: number } | undefined;
    if (append) run(service.appendStream({ streamId: stream(append.stream), pcm: audio(append.bytes) }), () => null);
    const many = step.appendMany as { stream: number; bytes: number; times: number } | undefined;
    if (many) {
      const failures = [];
      for (let time = 0; time < many.times; time += 1) {
        const result: any = await Effect.runPromise(
          Effect.result(service.appendStream({ streamId: stream(many.stream), pcm: audio(many.bytes) })),
        );
        if (result._tag === "Failure") failures.push(failure(result.failure.cause));
      }
      calls.push({ current: { state: "resolved", value: { failures } } });
    }
    if (typeof step.finish === "number")
      run(service.finishStream({ streamId: stream(step.finish) }), (value: any) => ({ text: summarize(value.text) }));
    if (typeof step.cancel === "number") {
      service.cancelStream({ streamId: stream(step.cancel) });
      calls.push({ current: { state: "resolved", value: null } });
    }
    const socket = typeof step.socket === "number" ? sockets[step.socket] : undefined;
    if (socket && typeof step.message === "string") socket.events.onMessage(step.message);
    if (socket && typeof step.reject === "number") socket.events.onRejected(step.reject);
    if (socket && step.close) socket.events.onClose();
    if (typeof step.advance === "number") await advance(step.advance);
    await settle();
    after.push({
      calls: calls.map((call, index) => (index >= started || call.current.state !== "pending" ? call.current : null)),
      events: events.slice(seenEvents),
      sockets: sockets.map((socket, index) => {
        const from = seenSent[index] ?? 0;
        seenSent[index] = socket.sent.length;
        return {
          url: socket.url,
          apiKey: socket.apiKey,
          sent: socket.sent.slice(from).map(summarize),
          closes: socket.closes,
        };
      }),
    });
    seenEvents = events.length;
  }
  for (const id of streamIds) if (id) service.cancelStream({ streamId: id });
  return { name, settings, key, steps, after };
}

const session = [];
for (const { name, steps } of SESSION_CASES) session.push({ name, steps, ...(await recordSession(steps)) });
const service = [];
for (const { name, settings, key, steps } of SERVICE_CASES)
  service.push(await recordService(name, settings, key, steps));
writeFileSync(resolve(fixtures, "ts-stream.json"), `${JSON.stringify({ session, service }, null, 1)}\n`);
console.log(`recorded ${session.length} session cases and ${service.length} service cases`);
process.exit(0);
