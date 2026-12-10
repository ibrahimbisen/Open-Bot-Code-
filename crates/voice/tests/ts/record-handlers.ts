// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records tests/fixtures/ts-handlers.json from the REAL voice handlers of src/main/ipc/voice-handlers.ts, called as
// Electron calls them (ipcMain.handle, sender check, payload decoder, `withReference`), over the real services that
// application-services.ts builds: VoiceTranscriptionService, VoiceSpeechService, VoiceServerService and their stores
// in a temp profile, with a test cipher. The speech runtime is missing, or present as an empty file (no model ever
// loads). Every address goes to a local mock HTTP server (Groq, the model downloads, cloud speech, a voice server);
// no real service, no real key. Each case is a list of renderer calls. For each call the case records:
//   - `wire`: the payload as the Tauri shim sends it: `encodeBytes` of crates/tauri-shell/web/src/ipc-bytes.ts turns
//     each `Uint8Array` into `{"$bytes": base64}`;
//   - `answer`: `{result}` with `encodeBytes` of the value (a `Uint8Array` answer becomes `{"$bytes"}`; the recorder
//     checks that `decodeBytes` gives the same bytes back), or `{error, reference}`;
//   - the events (`voice:model-status`, `voice:speech-model-status`, `voice:server-settings`) and the mock requests.
// At the end it records the files of the profile. tests/rpc_wire.rs sends `wire` to the Rust registry over the
// bridge's line protocol and compares. The stream rows (Scribe) and live voice are VOICE-B's (stream_parity.rs,
// live_parity.rs). Run from the repo root:
//   $OBC/tools/heavy.sh bun --preload ./crates/voice/tests/ts/voice-b-electron-stub.ts \
//     crates/voice/tests/ts/record-handlers.ts

import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type Server, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { Effect } from "effect";
import { IPC_ENDPOINTS } from "../../../../packages/contracts/src/ipc-endpoints";
import { DEFAULT_SPEECH_SETTINGS, defaultVoiceSettings } from "../../../../packages/contracts/src/ipc-voice";
import {
  PARAKEET_MODEL_DIRECTORY,
  PARAKEET_UNIFIED_MODEL_DIRECTORY,
  SUPERTONIC_MODEL_DIRECTORY,
} from "../../../../packages/contracts/src/speech-models";
import { errorReference } from "../../../../packages/user-errors/src/reference";
import { voiceIpcHandlers } from "../../../../src/main/ipc/voice-handlers";
import { SpeechPreferenceStore } from "../../../../src/main/speech-preference-store";
import { VoiceApiKeyStore } from "../../../../src/main/voice-api-key-store";
import {
  BARK_PLUS_MODEL_DIRECTORY,
  COHERE_TRANSCRIBE_MODEL_DIRECTORY,
  WHISPER_TURBO_MODEL_DIRECTORY,
} from "../../../../src/main/voice-model-service";
import { VoicePreferenceStore } from "../../../../src/main/voice-preference-store";
import { createVoiceServerPreferenceStore, VoiceServerService } from "../../../../src/main/voice-server-service";
import { VoiceSpeechService } from "../../../../src/main/voice-speech-service";
import { VoiceTranscriptionService } from "../../../../src/main/voice-transcription-service";
import { decodeBytes, encodeBytes } from "../../../tauri-shell/web/src/ipc-bytes";

const fixtures = resolve(import.meta.dir, "../fixtures");
const handlers = (globalThis as any).__voiceBHandlers as Map<string, (event: unknown, payload: unknown) => unknown>;
const TRUSTED_URL = "codebot-app://app/index.html";
const LOCALE = "en-US";

const fakeCipher = {
  canPersist: () => true,
  encrypt: (plain: string) => Buffer.concat([Buffer.from("enc:"), Buffer.from(plain).reverse()]),
  decrypt: (sealed: Buffer) => {
    if (sealed.subarray(0, 4).toString() !== "enc:") throw new Error("Cannot decrypt.");
    return Buffer.from(sealed.subarray(4)).reverse().toString();
  },
};

/** A mock answer: status, headers in order, and the body (text, base64 or a generated WAV). */
interface Answer {
  status?: number;
  headers?: [string, string][];
  body?: string;
  base64?: string;
  wav?: { rate: number; channels: number; frames: number };
}

/** A 16-bit PCM WAV of a 440 Hz tone (`wav` of record-server.ts, integer samples only). */
function wav({ rate, channels, frames }: { rate: number; channels: number; frames: number }): Buffer {
  const data = Buffer.alloc(frames * channels * 2);
  for (let frame = 0; frame < frames; frame += 1)
    for (let channel = 0; channel < channels; channel += 1) {
      const value = Math.sin((frame * (channel + 1) * 2 * Math.PI * 440) / rate) * 0.5;
      data.writeInt16LE(Math.round(value * 32767), (frame * channels + channel) * 2);
    }
  const header = Buffer.alloc(44);
  header.write("RIFF", 0);
  header.writeUInt32LE(36 + data.length, 4);
  header.write("WAVE", 8);
  header.write("fmt ", 12);
  header.writeUInt32LE(16, 16);
  header.writeUInt16LE(1, 20);
  header.writeUInt16LE(channels, 22);
  header.writeUInt32LE(rate, 24);
  header.writeUInt32LE(rate * channels * 2, 28);
  header.writeUInt16LE(channels * 2, 32);
  header.writeUInt16LE(16, 34);
  header.write("data", 36);
  header.writeUInt32LE(data.length, 40);
  return Buffer.concat([header, data]);
}

/** A payload of the case: `{$wav}` and `{$raw}` become a `Uint8Array`, as the renderer sends it. */
function payloadOf(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(payloadOf);
  if (value && typeof value === "object") {
    const record = value as Record<string, any>;
    if (record.$wav) return new Uint8Array(wav(record.$wav));
    if (Array.isArray(record.$raw)) return new Uint8Array(record.$raw);
    return Object.fromEntries(Object.entries(record).map(([key, item]) => [key, payloadOf(item)]));
  }
  return value;
}

const HEADERS = ["authorization", "accept", "content-type", "xi-api-key"];

/** The body as the fixture shows it: JSON, the parts of a form, or text (`shownBody` of record-server.ts). */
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

/** Raw HTTP/1.1, as tests/server_mock/mod.rs: one request per connection, the answer of `routes["METHOD path"]`. */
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
      const payload = answer.wav
        ? wav(answer.wav)
        : answer.base64 !== undefined
          ? Buffer.from(answer.base64, "base64")
          : Buffer.from(answer.body ?? "");
      const lines = [`HTTP/1.1 ${answer.status ?? 200} X`];
      const given = answer.headers ?? [];
      for (const [name, value] of given) lines.push(`${name}: ${value}`);
      if (!given.some(([name]) => name.toLowerCase() === "content-length"))
        lines.push(`Content-Length: ${payload.length}`);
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

function placeholders(value: unknown, origin: string): unknown {
  const host = origin.replace(/^http:\/\//, "");
  const text = JSON.stringify(value === undefined ? null : value);
  return JSON.parse(text.replaceAll(origin, "http://{host}").replaceAll(host, "{host}"));
}

function fill<T>(value: T, origin: string): T {
  if (value === undefined) return value;
  return JSON.parse(JSON.stringify(value).replaceAll("http://{host}", origin)) as T;
}

function failure(error: unknown) {
  const cause = error instanceof Error && error.cause !== undefined ? error.cause : error;
  return {
    error: error instanceof Error ? error.message : String(error),
    reference: errorReference(error) ?? errorReference(cause) ?? null,
  };
}

/** `encodeBytes` of the shim, then a check that `decodeBytes` (the shim's reading of an answer) gives it back. */
function wire(value: unknown): unknown {
  const encoded = encodeBytes(value === undefined ? null : value);
  const json = JSON.parse(JSON.stringify(encoded));
  if (!isDeepStrictEqual(decodeBytes(json), value === undefined ? null : value) && !isDeepStrictEqual(json, value))
    throw new Error(`the shim does not give back ${JSON.stringify(json).slice(0, 200)}`);
  return json;
}

type Call = [channel: string, payload?: unknown];

interface HandlerCase {
  name: string;
  /** Put an empty speech runtime file in the resource folder (Electron: `sherpa-onnx.node`). */
  runtime?: boolean;
  routes?: Record<string, Answer>;
  calls: Call[];
}

const V = IPC_ENDPOINTS.voice;
const WAV = (frames: number) => ({ $wav: { rate: 16_000, channels: 1, frames } });
const SPEECH = (changes: Record<string, unknown>) => ({ ...DEFAULT_SPEECH_SETTINGS, ...changes });
const SERVER_ROUTES = {
  dictation: true,
  speech: true,
  transcriptionModel: "org/whisper-1",
  speechModel: "kokoro",
  voice: "af_bella",
};
const GROQ = "POST /openai/v1/audio/transcriptions";

const CASES: HandlerCase[] = [
  {
    name: "a new profile without the speech runtime",
    calls: [
      [V.getSettings.channel],
      [V.getModelStatus.channel],
      [V.getModelStatuses.channel],
      [V.prepareModel.channel],
      [V.downloadModel.channel, { modelId: "whisper-turbo" }],
      [V.downloadModel.channel, { modelId: "elevenlabs-scribe-v2-realtime" }],
      [V.downloadModel.channel, { modelId: "groq-whisper-large-v3" }],
      [V.cancelModelDownload.channel, { modelId: "parakeet-tdt-0.6b-v3" }],
      [V.cancelModelDownload.channel, { modelId: "groq-whisper-large-v3-turbo" }],
      [V.removeModel.channel, { modelId: "elevenlabs-scribe-v2-realtime" }],
      [V.removeModel.channel, { modelId: "bark-3.0-plus" }],
      [V.transcribe.channel, { audio: WAV(1600) }],
      [V.getSpeechSettings.channel],
      [V.getSpeechModelStatus.channel],
      [V.downloadSpeechModel.channel],
      [V.cancelSpeechModelDownload.channel],
      [V.removeSpeechModel.channel],
      [V.speak.channel, { text: "Hello.", language: "en" }],
      [V.speak.channel, { text: "Hello.", language: null }],
      [V.warmSpeech.channel],
      [V.getServer.channel],
    ],
  },
  {
    name: "inputs are checked first",
    calls: [
      [V.transcribe.channel, null],
      [V.transcribe.channel, { audio: "UklGRg==" }],
      [V.transcribe.channel, { audio: [82, 73, 70, 70] }],
      [V.transcribe.channel, { audio: { $raw: [1, 2, 3] } }],
      [V.transcribe.channel, { audio: { $wav: { rate: 8_000, channels: 1, frames: 100 } } }],
      [V.transcribe.channel, { audio: { $wav: { rate: 16_000, channels: 2, frames: 100 } } }],
      [V.downloadModel.channel, { modelId: "nope" }],
      [V.downloadModel.channel],
      [V.removeModel.channel, {}],
      [V.setSettings.channel, { modelId: "whisper-turbo" }],
      [V.setSettings.channel, { modelId: "whisper-turbo", language: "xx" }],
      [V.setApiKey.channel, { provider: "openai", key: "k" }],
      [V.setApiKey.channel, { provider: "groq", key: "  " }],
      [V.setApiKey.channel, { provider: "groq", key: "a b" }],
      [V.setApiKey.channel, { provider: "groq", key: "x".repeat(4097) }],
      [V.setSpeechApiKey.channel, { provider: "groq", key: "k" }],
      [V.setSpeechSettings.channel, SPEECH({ speed: 9 })],
      [V.speak.channel, { text: "  ", language: "en" }],
      [V.speak.channel, { text: "Hi", language: "xx" }],
      [V.speak.channel, { text: "x".repeat(20_001), language: "en" }],
    ],
  },
  {
    name: "settings are saved",
    calls: [
      [V.setSettings.channel, { modelId: "whisper-turbo", language: "de", extra: true }],
      [V.getSettings.channel],
      [V.getModelStatus.channel],
      [V.setSpeechSettings.channel, SPEECH({ readReplies: true, voice: "M2", speed: 1.25, extra: 1 })],
      [V.getSpeechSettings.channel],
      [V.setSpeechSettings.channel, SPEECH({ modelId: "xai-tts", xaiVoice: "sal" })],
      [V.getSpeechModelStatus.channel],
      [V.setSpeechSettings.channel, SPEECH({ modelId: "elevenlabs-v3" })],
    ],
  },
  {
    name: "keys are saved, announced and removed",
    calls: [
      [V.setSettings.channel, { modelId: "groq-whisper-large-v3", language: "en" }],
      [V.setApiKey.channel, { provider: "groq", key: "  gsk-test-1  " }],
      [V.getModelStatus.channel],
      [V.setApiKey.channel, { provider: "elevenlabs", key: "xi-test-1" }],
      [V.setSpeechSettings.channel, SPEECH({ modelId: "elevenlabs-v3" })],
      [V.setSpeechApiKey.channel, { provider: "elevenlabs", key: "xi-test-2" }],
      [V.setSpeechApiKey.channel, { provider: "xai", key: "xai-test-1" }],
      [V.getModelStatuses.channel],
      [V.setApiKey.channel, { provider: "elevenlabs", key: null }],
      [V.setSpeechApiKey.channel, { provider: "xai", key: null }],
      [V.setApiKey.channel, { provider: "groq", key: null }],
      [V.getModelStatus.channel],
    ],
  },
  {
    name: "Groq transcribes a recording",
    routes: {
      [GROQ]: { headers: [["Content-Type", "application/json"]], body: JSON.stringify({ text: "  hello there \n" }) },
    },
    calls: [
      [V.setSettings.channel, { modelId: "groq-whisper-large-v3-turbo", language: "de" }],
      [V.transcribe.channel, { audio: WAV(1600) }],
      [V.setApiKey.channel, { provider: "groq", key: "gsk-test-1" }],
      [V.transcribe.channel, { audio: WAV(1600) }],
      [V.setSettings.channel, { modelId: "groq-whisper-large-v3", language: "automatic" }],
      [V.transcribe.channel, { audio: WAV(0) }],
    ],
  },
  ...[401, 429, 500].map(
    (status): HandlerCase => ({
      name: `Groq answers ${status}`,
      routes: { [GROQ]: { status, body: JSON.stringify({ error: { message: "refused" } }) } },
      calls: [
        [V.setSettings.channel, { modelId: "groq-whisper-large-v3", language: "en" }],
        [V.setApiKey.channel, { provider: "groq", key: "gsk-test-1" }],
        [V.transcribe.channel, { audio: WAV(800) }],
      ],
    }),
  ),
  {
    name: "a download fails at the model server",
    runtime: true,
    calls: [
      [V.getModelStatus.channel],
      [V.setSettings.channel, { modelId: "whisper-turbo", language: "en" }],
      [V.prepareModel.channel],
      [V.transcribe.channel, { audio: WAV(1600) }],
      [V.cancelModelDownload.channel, { modelId: "whisper-turbo" }],
      [V.removeModel.channel, { modelId: "whisper-turbo" }],
      [V.getSpeechModelStatus.channel],
      [V.downloadSpeechModel.channel],
      [V.speak.channel, { text: "Hello.", language: "en" }],
      [V.warmSpeech.channel],
      [V.removeSpeechModel.channel],
    ],
  },
  {
    name: "a voice server dictates and speaks",
    routes: {
      "POST /v1/audio/transcriptions": {
        headers: [["Content-Type", "application/json"]],
        body: JSON.stringify({ text: " from the server " }),
      },
      "POST /v1/audio/speech": {
        headers: [["Content-Type", "audio/wav"]],
        base64: wav({ rate: 24_000, channels: 1, frames: 480 }).toString("base64"),
      },
    },
    calls: [
      [V.setServer.channel, { server: { address: "http://{host}/v1", apiKey: "sk-server-1", routes: SERVER_ROUTES } }],
      [V.getServer.channel],
      [V.prepareModel.channel],
      [V.transcribe.channel, { audio: WAV(1600) }],
      [V.speak.channel, { text: "Read this.", language: "en" }],
      [V.warmSpeech.channel],
      [V.setServer.channel, { server: { address: "http://{host}/v1", routes: { ...SERVER_ROUTES, speech: false } } }],
      [V.warmSpeech.channel],
      [V.setServer.channel, { server: null }],
      [V.getServer.channel],
    ],
  },
  {
    name: "cloud speech answers audio",
    routes: {
      "POST /tts": {
        headers: [["Content-Type", "audio/wav"]],
        base64: wav({ rate: 24_000, channels: 1, frames: 240 }).toString("base64"),
      },
    },
    calls: [
      [V.setSpeechSettings.channel, SPEECH({ modelId: "xai-tts", xaiVoice: "eve" })],
      [V.speak.channel, { text: "Hello.", language: "en" }],
      [V.setSpeechApiKey.channel, { provider: "xai", key: "xai-test-1" }],
      [V.speak.channel, { text: "Hello.", language: null }],
      [V.warmSpeech.channel],
    ],
  },
];

function profileFiles(folder: string): Record<string, string> {
  return Object.fromEntries(
    readdirSync(folder)
      .filter((name) => name.endsWith(".json"))
      .sort()
      .map((name) => [name, readFileSync(join(folder, name), "utf8")]),
  );
}

const settle = async () => {
  for (let index = 0; index < 20; index += 1) await new Promise((done) => setImmediate(done));
};

async function recordCase(test: HandlerCase) {
  const scratch = mkdtempSync(join(tmpdir(), "voice-handlers-record-"));
  const server = await mock(test.routes ?? {});
  const origin = server.origin;
  try {
    const userData = join(scratch, "profile");
    const resources = join(scratch, "resources", "voice");
    mkdirSync(userData, { recursive: true });
    mkdirSync(resources, { recursive: true });
    if (test.runtime) {
      mkdirSync(join(resources, "runtime"));
      writeFileSync(join(resources, "runtime", "sherpa-onnx.node"), "");
    }
    const runtimes = join(userData, "runtimes");
    const keys = async (name: string) => {
      const store = new VoiceApiKeyStore({ path: join(userData, name), cipher: fakeCipher });
      await Effect.runPromise(store.load());
      return store;
    };
    const voicePreferences = new VoicePreferenceStore(join(userData, "voice-preference.json"), () =>
      defaultVoiceSettings(LOCALE),
    );
    await Effect.runPromise(voicePreferences.load());
    const elevenlabs = await keys("voice-api-key.json");
    const groq = await keys("groq-api-key.json");
    const modelFetch = (input: string | URL | Request, init?: RequestInit) =>
      fetch(String(input instanceof URL ? input.href : input).replace("https://huggingface.co", origin), init);
    const noHost = () => {
      throw new Error("no speech host in this recorder");
    };
    const voice = new VoiceTranscriptionService({
      resourcesRoot: resources,
      modelDirectories: {
        "parakeet-tdt-0.6b-v3": join(runtimes, PARAKEET_MODEL_DIRECTORY),
        "parakeet-unified-en-0.6b": join(runtimes, PARAKEET_UNIFIED_MODEL_DIRECTORY),
        "bark-3.0-plus": join(runtimes, BARK_PLUS_MODEL_DIRECTORY),
        "whisper-turbo": join(runtimes, WHISPER_TURBO_MODEL_DIRECTORY),
        "cohere-transcribe-03-2026": join(runtimes, COHERE_TRANSCRIBE_MODEL_DIRECTORY),
      },
      preferences: voicePreferences,
      apiKeys: { elevenlabs, groq },
      spawnHost: noHost as never,
      openStreamSocket: noHost as never,
      fetch: ((input: string | URL | Request, init?: RequestInit) =>
        fetch(String(input).replace("https://api.groq.com", origin), init)) as typeof fetch,
      modelFetch,
    });
    const speechPreferences = new SpeechPreferenceStore(join(userData, "speech-preference.json"));
    await Effect.runPromise(speechPreferences.load());
    const xai = await keys("xai-api-key.json");
    const speech = new VoiceSpeechService({
      resourcesRoot: resources,
      modelDirectory: join(runtimes, SUPERTONIC_MODEL_DIRECTORY),
      preferences: speechPreferences,
      spawnHost: noHost as never,
      apiKeys: { elevenlabs, xai },
      fetch: (input, init) =>
        fetch(
          String(input)
            .replace("https://api.x.ai/v1/tts", `${origin}/tts`)
            .replace("https://api.elevenlabs.io/v1/text-to-speech/", `${origin}/el/`),
          init,
        ),
      modelFetch,
    });
    const serverPreferences = createVoiceServerPreferenceStore(join(userData, "voice-server.json"));
    await Effect.runPromise(serverPreferences.load());
    const voiceServer = new VoiceServerService({
      preferences: serverPreferences,
      apiKeys: await keys("voice-server-key.json"),
    });
    const events: unknown[] = [];
    voice.on("modelStatus", (status) => events.push(["voice:model-status", status]));
    speech.on("modelStatus", (status) => events.push(["voice:speech-model-status", status]));
    voiceServer.on("settings", (settings) => events.push(["voice:server-settings", settings]));
    const group = voiceIpcHandlers({
      voice,
      speech,
      server: voiceServer,
      service: {} as never,
      remoteServers: { on: () => undefined } as never,
      forwardLiveEvent: () => undefined,
    });
    handlers.clear();
    const channels = new Map<string, string>();
    for (const [method, endpoint] of Object.entries(V)) channels.set((endpoint as { channel: string }).channel, method);
    for (const [method, bound] of Object.entries(group.voice)) (bound as any)((V as any)[method].channel);
    const steps = [];
    let seenEvents = 0;
    let seenRequests = 0;
    for (const [channel, given] of test.calls) {
      const call = handlers.get(channel);
      if (!call) throw new Error(`no handler for ${channel}`);
      const payload = payloadOf(fill(given, origin));
      let answer: unknown;
      try {
        answer = { result: wire(await call({ sender: {}, senderFrame: { url: TRUSTED_URL } }, payload)) };
      } catch (error) {
        answer = failure(error);
      }
      await settle();
      steps.push(
        placeholders(
          {
            channel,
            wire: given === undefined ? null : wire(payload),
            answer,
            events: wire(events.slice(seenEvents)),
            requests: server.requests.slice(seenRequests),
          },
          origin,
        ),
      );
      seenEvents = events.length;
      seenRequests = server.requests.length;
    }
    await Effect.runPromise(voice.shutdown());
    await Effect.runPromise(speech.shutdown());
    const files = placeholders(profileFiles(userData), origin);
    return { name: test.name, runtime: test.runtime === true, routes: test.routes ?? {}, steps, files };
  } finally {
    await server.close();
    rmSync(scratch, { recursive: true, force: true });
  }
}

if (!existsSync(fixtures)) throw new Error("run from the repo root");
const recorded = [];
for (const test of CASES) recorded.push(await recordCase(test));
writeFileSync(
  resolve(fixtures, "ts-handlers.json"),
  `${JSON.stringify({ locale: LOCALE, cases: recorded }, null, 1)}\n`,
);
console.log(`recorded ${recorded.length} handler cases`);
process.exit(0);
