// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records tests/fixtures/ts-server.json from the REAL TypeScript VoiceServerService (src/main/voice-server-service.ts)
// and speakInCloud (src/main/voice-cloud-speech.ts) against a local mock HTTP server (raw HTTP/1.1 on 127.0.0.1; no
// real service, no real key). Each case sets up the saved server and key, runs one call as the IPC handler does
// (`voice-handlers.ts`), and records the answer or error (text and errorReference), the requests the mock got (method,
// path, the headers that matter, the body), the `settings` events and the files. The mock origin shows as
// `http://{host}` and the host as `{host}`. tests/server_parity.rs and tests/cloud_speech_parity.rs replay the cases
// against the Rust port with the same mock. Run from the repo root:
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/voice/tests/ts/record-server.ts
// One case waits for the 8 s probe limit, one for the 60 s speech limit.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type Server, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Effect } from "effect";
import { CLOUD_SPEECH_MODELS } from "../../../../packages/contracts/src/ipc-voice";
import { errorReference } from "../../../../packages/user-errors/src/reference";
import { parseVoiceServerConnection, parseVoiceServerSave } from "../../../../src/main/ipc/voice-inputs";
import { VoiceApiKeyStore } from "../../../../src/main/voice-api-key-store";
import { speakInCloud } from "../../../../src/main/voice-cloud-speech";
import { createVoiceServerPreferenceStore, VoiceServerService } from "../../../../src/main/voice-server-service";

const fixtures = resolve(import.meta.dir, "../fixtures");

const fakeCipher = {
  canPersist: () => true,
  encrypt: (plain: string) => Buffer.concat([Buffer.from("enc:"), Buffer.from(plain).reverse()]),
  decrypt: (sealed: Buffer) => {
    if (sealed.subarray(0, 4).toString() !== "enc:") throw new Error("Cannot decrypt.");
    return Buffer.from(sealed.subarray(4)).reverse().toString();
  },
};

/** A mock answer: status, headers in order, and the body (text, base64, a generated WAV, or none with `hang`). */
interface Answer {
  status?: number;
  headers?: [string, string][];
  body?: string;
  base64?: string;
  wav?: { rate: number; channels: number; float?: boolean; frames: number };
  hang?: boolean;
}

export function wav({ rate, channels, float, frames }: { rate: number; channels: number; float?: boolean; frames: number }) {
  const bytes = float ? 4 : 2;
  const data = Buffer.alloc(frames * channels * bytes);
  for (let frame = 0; frame < frames; frame += 1)
    for (let channel = 0; channel < channels; channel += 1) {
      const value = Math.sin((frame * (channel + 1) * 2 * Math.PI * 440) / rate) * 0.5;
      const at = (frame * channels + channel) * bytes;
      if (float) data.writeFloatLE(value, at);
      else data.writeInt16LE(Math.round(value * 32767), at);
    }
  const header = Buffer.alloc(44);
  header.write("RIFF", 0);
  header.writeUInt32LE(36 + data.length, 4);
  header.write("WAVE", 8);
  header.write("fmt ", 12);
  header.writeUInt32LE(16, 16);
  header.writeUInt16LE(float ? 3 : 1, 20);
  header.writeUInt16LE(channels, 22);
  header.writeUInt32LE(rate, 24);
  header.writeUInt32LE(rate * channels * bytes, 28);
  header.writeUInt16LE(channels * bytes, 32);
  header.writeUInt16LE(bytes * 8, 34);
  header.write("data", 36);
  header.writeUInt32LE(data.length, 40);
  return Buffer.concat([header, data]);
}

function bodyOf(answer: Answer): Buffer {
  if (answer.wav) return wav(answer.wav);
  if (answer.base64 !== undefined) return Buffer.from(answer.base64, "base64");
  return Buffer.from(answer.body ?? "");
}

const HEADERS = ["authorization", "accept", "content-type", "xi-api-key"];

/** The body as the fixture shows it: JSON, the parts of a form, or text. */
function shownBody(contentType: string, body: Buffer): unknown {
  if (body.length === 0) return null;
  const boundary = /boundary=(.+)$/.exec(contentType)?.[1];
  if (boundary) {
    const parts = [];
    for (const chunk of body.toString("latin1").split(`--${boundary}`).slice(1, -1)) {
      const [head, ...rest] = chunk.slice(2).split("\r\n\r\n");
      const data = Buffer.from(rest.join("\r\n\r\n").slice(0, -2), "latin1");
      const disposition = /name="([^"]*)"(?:; filename="([^"]*)")?/.exec(head ?? "");
      const type = /Content-Type: (.+)/i.exec(head ?? "")?.[1] ?? null;
      parts.push({
        name: disposition?.[1] ?? null,
        filename: disposition?.[2] ?? null,
        contentType: type,
        data: type ? { $base64: data.toString("base64") } : data.toString("utf8"),
      });
    }
    return { $form: parts };
  }
  const text = body.toString("utf8");
  try {
    return { $json: JSON.parse(text) };
  } catch {
    return text;
  }
}

interface Mock {
  origin: string;
  requests: unknown[];
  close(): Promise<void>;
}

/** Raw HTTP/1.1: one request per connection; the answer of `routes["METHOD path"]` or 404. */
async function mock(routes: Record<string, Answer>): Promise<Mock> {
  const requests: unknown[] = [];
  const sockets = new Set<Socket>();
  const server: Server = createServer((socket) => {
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
    socket.on("error", () => {});
    let received = Buffer.alloc(0);
    let done = false;
    socket.on("data", (chunk) => {
      if (done) return;
      received = Buffer.concat([received, chunk]);
      const end = received.indexOf("\r\n\r\n");
      if (end < 0) return;
      const head = received.subarray(0, end).toString("latin1").split("\r\n");
      const [method, path] = (head[0] ?? "").split(" ");
      const headers: Record<string, string> = {};
      for (const line of head.slice(1)) {
        const colon = line.indexOf(":");
        headers[line.slice(0, colon).trim().toLowerCase()] = line.slice(colon + 1).trim();
      }
      const length = Number(headers["content-length"] ?? 0);
      if (received.length < end + 4 + length) return;
      done = true;
      const body = received.subarray(end + 4, end + 4 + length);
      const contentType = headers["content-type"] ?? "";
      requests.push({
        method,
        path,
        headers: Object.fromEntries(
          HEADERS.filter((name) => name in headers).map((name) => [
            name,
            name === "content-type" ? contentType.replace(/boundary=.+$/, "boundary=<boundary>") : headers[name],
          ]),
        ),
        body: shownBody(contentType, body),
      });
      const answer = routes[`${method} ${(path ?? "").split("?")[0]}`] ?? { status: 404, body: "no route" };
      if (answer.hang) return;
      const payload = bodyOf(answer);
      const lines = [`HTTP/1.1 ${answer.status ?? 200} X`];
      const given = answer.headers ?? [];
      for (const [name, value] of given) lines.push(`${name}: ${value}`);
      if (!given.some(([name]) => name.toLowerCase() === "content-length")) lines.push(`Content-Length: ${payload.length}`);
      lines.push("Connection: close");
      socket.end(Buffer.concat([Buffer.from(`${lines.join("\r\n")}\r\n\r\n`, "latin1"), payload]));
    });
  });
  await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready));
  const port = (server.address() as { port: number }).port;
  return {
    origin: `http://127.0.0.1:${port}`,
    requests,
    close: () =>
      new Promise((closed) => {
        for (const socket of sockets) socket.destroy();
        server.close(() => closed());
      }),
  };
}

async function closedPort(): Promise<string> {
  const server = createServer();
  await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready));
  const port = (server.address() as { port: number }).port;
  await new Promise((closed) => server.close(closed));
  return `http://127.0.0.1:${port}`;
}

function failure(error: unknown) {
  return { error: error instanceof Error ? error.message : String(error), reference: errorReference(error) ?? null };
}

async function outcome(run: () => Promise<unknown>) {
  try {
    return { result: await run() };
  } catch (error) {
    return failure(error);
  }
}

function toWire(value: unknown): unknown {
  if (value instanceof Uint8Array) return { $bytes: Buffer.from(value).toString("base64") };
  if (Array.isArray(value)) return value.map(toWire);
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, toWire(item)]));
  return value;
}

function placeholders(value: unknown, origin: string): unknown {
  const host = origin.replace(/^http:\/\//, "");
  const text = JSON.stringify(value === undefined ? null : value);
  return JSON.parse(text.replaceAll(origin, "http://{host}").replaceAll(host, "{host}"));
}

function fill<T>(value: T, origin: string): T {
  return JSON.parse(JSON.stringify(value).replaceAll("http://{host}", origin)) as T;
}

const ROUTES_ON = { dictation: true, speech: true, transcriptionModel: "org/whisper-1", speechModel: "kokoro", voice: "af_bella" };
const MODELS = {
  status: 200,
  headers: [["Content-Type", "application/json"]] as [string, string][],
  body: JSON.stringify({
    data: [
      { id: "Systran/faster-whisper-small" },
      { id: "kokoro" },
      { id: "gpt-4o-realtime-preview" },
      { id: "other-model" },
      { id: "custom-asr", task: "automatic-speech-recognition" },
    ],
  }),
};
const short = (frames: number) => ({ rate: 16_000, channels: 1, frames });

interface ServerCase {
  name: string;
  saved?: { address: string; routes: typeof ROUTES_ON } | null;
  savedKey?: string | null;
  routes?: Record<string, Answer>;
  unreachable?: boolean;
  call:
    | { probe: unknown }
    | { set: unknown }
    | { transcribe: { audio: { rate: number; channels: number; frames: number }; language: string } }
    | { speak: string };
}

const SERVER_CASES: ServerCase[] = [
  {
    name: "probe lists models and voices",
    routes: { "GET /v1/models": MODELS, "GET /v1/audio/voices": { body: JSON.stringify({ voices: ["af_bella", { voice_id: "am_adam" }, "af_bella"] }) } },
    call: { probe: { address: "http://{host}/v1/", apiKey: " sk-typed " } },
  },
  {
    name: "probe falls back to the second voice path",
    routes: {
      "GET /models": MODELS,
      "GET /audio/voices": { status: 404 },
      "GET /audio/speech/voices": { body: JSON.stringify({ data: [{ id: "v1" }, { name: "v2" }] }) },
    },
    call: { probe: { address: "http://{host}" } },
  },
  {
    name: "probe falls back to the OpenAI voices",
    routes: { "GET /models": MODELS, "GET /audio/voices": { body: "not json" }, "GET /audio/speech/voices": { body: "[]" } },
    call: { probe: { address: "http://{host}", apiKey: null } },
  },
  {
    name: "probe without speech models asks for no voices",
    routes: { "GET /models": { body: JSON.stringify({ data: [{ id: "whisper-1" }] }) } },
    call: { probe: { address: "http://{host}" } },
  },
  { name: "probe 401", routes: { "GET /models": { status: 401 } }, call: { probe: { address: "http://{host}" } } },
  { name: "probe 403", routes: { "GET /models": { status: 403 } }, call: { probe: { address: "http://{host}" } } },
  { name: "probe 404", routes: {}, call: { probe: { address: "http://{host}" } } },
  { name: "probe 500", routes: { "GET /models": { status: 500 } }, call: { probe: { address: "http://{host}" } } },
  {
    name: "probe redirect",
    routes: { "GET /models": { status: 302, headers: [["Location", "http://example.invalid/"]] } },
    call: { probe: { address: "http://{host}" } },
  },
  { name: "probe invalid JSON", routes: { "GET /models": { body: "{" } }, call: { probe: { address: "http://{host}" } } },
  { name: "probe no model list", routes: { "GET /models": { body: "{\"models\":[]}" } }, call: { probe: { address: "http://{host}" } } },
  {
    name: "probe too large by length",
    routes: { "GET /models": { headers: [["Content-Length", "2000000"]], body: "" } },
    call: { probe: { address: "http://{host}" } },
  },
  { name: "probe too large", routes: { "GET /models": { body: `{"data":[],"x":"${"a".repeat(1_048_600)}"}` } }, call: { probe: { address: "http://{host}" } } },
  { name: "probe unreachable", unreachable: true, call: { probe: { address: "http://{host}" } } },
  { name: "probe timeout", routes: { "GET /models": { hang: true } }, call: { probe: { address: "http://{host}" } } },
  {
    name: "probe uses the saved key for the same origin",
    saved: { address: "http://{host}/other", routes: ROUTES_ON },
    savedKey: "sk-saved",
    routes: { "GET /v2/models": { body: JSON.stringify({ data: [] }) } },
    call: { probe: { address: "http://{host}/v2" } },
  },
  {
    name: "probe does not send the saved key to another origin",
    saved: { address: "http://127.0.0.2:9/", routes: ROUTES_ON },
    savedKey: "sk-saved",
    routes: { "GET /models": { body: JSON.stringify({ data: [] }) } },
    call: { probe: { address: "http://{host}" } },
  },
  { name: "probe input refused", call: { probe: { address: "ftp://x" } } },
  {
    name: "set a server with a key",
    call: { set: { server: { address: "http://{host}/v1", apiKey: "sk-new", routes: { ...ROUTES_ON, extra: 1 } } } },
  },
  {
    name: "set keeps the saved key for the same origin",
    saved: { address: "http://{host}/v1", routes: ROUTES_ON },
    savedKey: "sk-saved",
    call: { set: { server: { address: "http://{host}/v2", routes: { ...ROUTES_ON, speech: false } } } },
  },
  {
    name: "set drops the key for another origin",
    saved: { address: "http://127.0.0.2:9/", routes: ROUTES_ON },
    savedKey: "sk-saved",
    call: { set: { server: { address: "http://{host}", apiKey: "", routes: ROUTES_ON } } },
  },
  { name: "set removes the server", saved: { address: "http://{host}", routes: ROUTES_ON }, savedKey: "sk-saved", call: { set: { server: null } } },
  { name: "set input refused", call: { set: { server: { address: "http://{host}", routes: { dictation: true } } } } },
  {
    name: "transcribe",
    saved: { address: "http://{host}/v1/", routes: ROUTES_ON },
    savedKey: "sk-saved",
    routes: { "POST /v1/audio/transcriptions": { body: JSON.stringify({ text: "  hello there \n" }) } },
    call: { transcribe: { audio: short(1600), language: "de" } },
  },
  {
    name: "transcribe automatic language without key",
    saved: { address: "http://{host}", routes: ROUTES_ON },
    routes: { "POST /audio/transcriptions": { body: JSON.stringify({ text: "x", segments: [] }) } },
    call: { transcribe: { audio: short(800), language: "automatic" } },
  },
  {
    name: "transcribe 404 names the model",
    saved: { address: "http://{host}", routes: ROUTES_ON },
    routes: { "POST /audio/transcriptions": { status: 404 } },
    call: { transcribe: { audio: short(800), language: "automatic" } },
  },
  {
    name: "transcribe 401",
    saved: { address: "http://{host}", routes: ROUTES_ON },
    routes: { "POST /audio/transcriptions": { status: 401 } },
    call: { transcribe: { audio: short(800), language: "en" } },
  },
  {
    name: "transcribe invalid answer",
    saved: { address: "http://{host}", routes: ROUTES_ON },
    routes: { "POST /audio/transcriptions": { body: JSON.stringify({ text: 3 }) } },
    call: { transcribe: { audio: short(800), language: "en" } },
  },
  {
    name: "transcribe array answer",
    saved: { address: "http://{host}", routes: ROUTES_ON },
    routes: { "POST /audio/transcriptions": { body: "[\"text\"]" } },
    call: { transcribe: { audio: short(800), language: "en" } },
  },
  { name: "transcribe without a server", call: { transcribe: { audio: short(800), language: "en" } } },
  {
    name: "transcribe with dictation off",
    saved: { address: "http://{host}", routes: { ...ROUTES_ON, dictation: false } },
    call: { transcribe: { audio: short(800), language: "en" } },
  },
  {
    name: "speak",
    saved: { address: "http://{host}/v1", routes: ROUTES_ON },
    savedKey: "sk-saved",
    routes: { "POST /v1/audio/speech": { headers: [["Content-Type", "audio/wav"]], wav: { rate: 24_000, channels: 1, frames: 1200 } } },
    call: { speak: "Hello \"there\"\n" },
  },
  {
    name: "speak stereo float",
    saved: { address: "http://{host}", routes: ROUTES_ON },
    routes: { "POST /audio/speech": { wav: { rate: 22_050, channels: 2, float: true, frames: 300 } } },
    call: { speak: "Hi" },
  },
  {
    name: "speak invalid audio",
    saved: { address: "http://{host}", routes: ROUTES_ON },
    routes: { "POST /audio/speech": { body: "RIFF" } },
    call: { speak: "Hi" },
  },
  {
    name: "speak too large by length",
    saved: { address: "http://{host}", routes: ROUTES_ON },
    routes: { "POST /audio/speech": { headers: [["Content-Length", "40000000"]], body: "" } },
    call: { speak: "Hi" },
  },
  {
    name: "speak with speech off",
    saved: { address: "http://{host}", routes: { ...ROUTES_ON, speech: false } },
    call: { speak: "Hi" },
  },
];

async function recordServerCase(test: ServerCase) {
  const scratch = mkdtempSync(join(tmpdir(), "voice-server-record-"));
  // Generated WAV answers and recordings go into the fixture as bytes, so that Rust replays the same bytes.
  const routes: Record<string, Answer> = Object.fromEntries(
    Object.entries(test.routes ?? {}).map(([route, answer]) => [
      route,
      answer.wav ? { ...answer, wav: undefined, base64: wav(answer.wav).toString("base64") } : answer,
    ]),
  );
  const server = await mock(routes);
  const origin = test.unreachable ? await closedPort() : server.origin;
  try {
    const preferencesPath = join(scratch, "voice-server.json");
    const keyPath = join(scratch, "voice-server-key.json");
    const saved = test.saved === undefined ? undefined : fill(test.saved, origin);
    if (saved !== undefined) writeFileSync(preferencesPath, `${JSON.stringify({ version: 1, server: saved })}\n`);
    if (test.savedKey)
      writeFileSync(keyPath, `${JSON.stringify({ version: 1, key: fakeCipher.encrypt(test.savedKey).toString("base64") })}\n`);
    const preferences = createVoiceServerPreferenceStore(preferencesPath);
    await Effect.runPromise(preferences.load());
    const apiKeys = new VoiceApiKeyStore({ path: keyPath, cipher: fakeCipher as never });
    await Effect.runPromise(apiKeys.load());
    const service = new VoiceServerService({ preferences, apiKeys });
    const events: unknown[] = [];
    service.on("settings", (settings) => events.push(settings));
    const call = fill(test.call, origin) as ServerCase["call"];
    const recording = "transcribe" in call ? wav(call.transcribe.audio) : null;
    const run = (effect: Effect.Effect<unknown, { cause: unknown }>) =>
      Effect.runPromise(Effect.result(effect)).then((result: any) => {
        if (result._tag === "Failure") throw result.failure.cause;
        return result.success;
      });
    const answer = await outcome(async () => {
      if ("probe" in call) return run(service.probe(parseVoiceServerConnection(call.probe)));
      if ("set" in call) return run(service.set(parseVoiceServerSave(call.set).server));
      if ("transcribe" in call) return run(service.transcribe(recording as Buffer, call.transcribe.language as never));
      return run(service.speak(call.speak));
    });
    const read = (path: string) => {
      try {
        return readFileSync(path, "utf8");
      } catch {
        return null;
      }
    };
    return placeholders(
      {
        name: test.name,
        saved: saved ?? null,
        savedKey: test.savedKey ?? null,
        routes: JSON.parse(JSON.stringify(routes)),
        unreachable: test.unreachable ?? false,
        call:
          "transcribe" in call && recording
            ? { transcribe: { audio: { $bytes: recording.toString("base64") }, language: call.transcribe.language } }
            : call,
        dictates: service.dictates(),
        speaks: service.speaks(),
        before: saved === undefined ? null : `${JSON.stringify({ version: 1, server: saved })}\n`,
        answer: toWire(answer),
        get: service.get(),
        requests: server.requests,
        events,
        files: { server: read(preferencesPath), key: read(keyPath) },
      },
      origin,
    );
  } finally {
    await server.close();
    rmSync(scratch, { recursive: true, force: true });
  }
}

interface SpeechCase {
  name: string;
  model: string;
  language: string | null;
  elevenLabsVoice?: string;
  xaiVoice?: string;
  key?: string;
  text?: string;
  answer: Answer;
}

const SPEECH_CASES: SpeechCase[] = [
  { name: "xai pcm", model: "xai-tts", language: "pt", answer: { base64: Buffer.from([1, 2, 3, 4, 5]).toString("base64") } },
  { name: "xai unknown language", model: "xai-tts", language: "nl", answer: { base64: "AAAA" } },
  { name: "xai no language", model: "xai-tts", language: null, xaiVoice: "rex", answer: { base64: "AAAA" } },
  { name: "elevenlabs flash", model: "elevenlabs-flash-v2.5", language: "de", answer: { base64: "AQIDBA==" } },
  { name: "elevenlabs unlisted language", model: "elevenlabs-v3", language: "et", answer: { base64: "AQIDBA==" } },
  { name: "elevenlabs multilingual", model: "elevenlabs-multilingual-v2", language: "fr", elevenLabsVoice: "george", answer: { base64: "AQIDBA==" } },
  { name: "elevenlabs v4", model: "elevenlabs-v4", language: null, answer: { base64: "AQIDBA==" } },
  { name: "elevenlabs v4 turbo", model: "elevenlabs-v4-turbo", language: "ja", answer: { base64: "AQIDBA==" } },
  {
    name: "json audio",
    model: "elevenlabs-v3",
    language: "en",
    answer: { headers: [["Content-Type", "application/json; charset=utf-8"]], body: JSON.stringify({ audio: "AQIDBAU=" }) },
  },
  { name: "json without audio", model: "elevenlabs-v3", language: "en", answer: { headers: [["Content-Type", "application/json"]], body: "{}" } },
  { name: "one byte", model: "xai-tts", language: "en", answer: { base64: "AQ==" } },
  { name: "empty", model: "xai-tts", language: "en", answer: { body: "" } },
  {
    name: "quota",
    model: "elevenlabs-v3",
    language: "en",
    answer: { status: 401, body: JSON.stringify({ detail: { status: "quota_exceeded", message: "Over quota" } }) },
  },
  { name: "401", model: "elevenlabs-v3", language: "en", answer: { status: 401, body: "" } },
  { name: "403", model: "xai-tts", language: "en", answer: { status: 403, body: JSON.stringify({ detail: "nope" }) } },
  { name: "429", model: "xai-tts", language: "en", answer: { status: 429, body: JSON.stringify({ detail: "slow down" }) } },
  {
    name: "a reason with the key masked",
    model: "elevenlabs-v3",
    language: "en",
    key: "xi-secret-1",
    answer: { status: 400, body: JSON.stringify({ detail: { message: `  Key xi-secret-1 cannot use ${"v".repeat(400)}` } }) },
  },
  { name: "a string reason", model: "xai-tts", language: "en", answer: { status: 422, body: JSON.stringify({ detail: "Text is too long." }) } },
  { name: "no reason", model: "xai-tts", language: "en", answer: { status: 500, body: "<html>" } },
  { name: "a bad detail", model: "xai-tts", language: "en", answer: { status: 500, body: JSON.stringify({ detail: { message: 5 } }) } },
  { name: "a redirect", model: "xai-tts", language: "en", answer: { status: 302, headers: [["Location", "http://example.invalid/"]], body: "" } },
  { name: "too large by length", model: "xai-tts", language: "en", answer: { headers: [["Content-Length", "20000000"]], body: "" } },
  { name: "a model without an ElevenLabs id", model: "elevenlabs-unknown", language: "en", answer: { base64: "AAAA" } },
  { name: "timeout", model: "xai-tts", language: "en", answer: { hang: true } },
];

async function recordSpeechCase(test: SpeechCase, unreachable = false) {
  const routes: Record<string, Answer> = { "POST /tts": test.answer };
  for (const id of ["Xb7hH8MSUJpSbSDYk0k2", "JBFqnCBsd6RMkjVDRZzb", "cgSgspJ2msm6clMCkdW9", "undefined"])
    routes[`POST /el/${id}`] = test.answer;
  const server = await mock(routes);
  const origin = unreachable ? await closedPort() : server.origin;
  try {
    const model = CLOUD_SPEECH_MODELS.find((entry) => entry.id === test.model) ?? { id: test.model, provider: "elevenlabs", name: "?" };
    const fetcher = (input: string | URL | Request, init?: RequestInit) =>
      fetch(
        String(input)
          .replace("https://api.x.ai/v1/tts", `${origin}/tts`)
          .replace("https://api.elevenlabs.io/v1/text-to-speech/", `${origin}/el/`),
        init,
      );
    const request = {
      model: model as never,
      key: test.key ?? "key-1",
      text: test.text ?? "Hello.",
      language: test.language as never,
      elevenLabsVoice: (test.elevenLabsVoice ?? "jessica") as never,
      xaiVoice: (test.xaiVoice ?? "eve") as never,
    };
    const answer = await outcome(() =>
      Effect.runPromise(Effect.result(speakInCloud(fetcher, request))).then((result: any) => {
        if (result._tag === "Failure") throw result.failure.cause;
        return result.success;
      }),
    );
    return placeholders({ ...test, reply: test.answer, unreachable, request: { ...request, model: model.id }, answer: toWire(answer), requests: server.requests }, origin);
  } finally {
    await server.close();
  }
}

const server = [];
for (const test of SERVER_CASES) server.push(await recordServerCase(test));
const speech = [];
for (const test of SPEECH_CASES) speech.push(await recordSpeechCase(test));
speech.push(await recordSpeechCase({ name: "unreachable", model: "xai-tts", language: "en", answer: {} }, true));
writeFileSync(resolve(fixtures, "ts-server.json"), `${JSON.stringify({ server, speech }, null, 1)}\n`);
console.log(`recorded ${server.length} server cases and ${speech.length} speech cases`);
process.exit(0);
