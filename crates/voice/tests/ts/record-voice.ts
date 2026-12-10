// biome-ignore-all lint: recorder script, run by hand with bun.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Effect } from "effect";
import {
  DEFAULT_SPEECH_SETTINGS,
  defaultVoiceSettings,
  modelLanguage,
  VOICE_MODELS,
} from "../../../../packages/contracts/src/ipc-voice";
import {
  decodeVoiceServerWav,
  encodeVoiceServerWav,
  shortVoiceServerModel,
  voiceServerHost,
  voiceServerModelLists,
  voiceServerVoiceNames,
} from "../../../../packages/contracts/src/voice-server";
import { errorReference } from "../../../../packages/user-errors/src/reference";
import { agentRequest } from "../../../../src/main/ipc/agent-inputs";
import * as inputs from "../../../../src/main/ipc/voice-inputs";
import { liveVoiceOf } from "../../../../src/main/live-voice-choice";
import { SpeechPreferenceStore } from "../../../../src/main/speech-preference-store";
import { savedKeyError, VoiceApiKeyStore } from "../../../../src/main/voice-api-key-store";
import { VoicePreferenceStore } from "../../../../src/main/voice-preference-store";
import { createVoiceServerPreferenceStore } from "../../../../src/main/voice-server-service";
import CASES from "./voice-cases.json";

const root = resolve(import.meta.dir, "../../../..");
const fixtures = resolve(import.meta.dir, "../fixtures");
const scratch = mkdtempSync(join(tmpdir(), "voice-record-"));

async function hostExports(file: string, names: string[]): Promise<Record<string, any>> {
  const source = readFileSync(join(root, "src/main", file), "utf8");
  const copy = join(scratch, file);
  writeFileSync(copy, `${source}\nexport { ${names.join(", ")} };\n`);
  return import(copy);
}

function toWire(value: unknown): unknown {
  if (value instanceof Uint8Array) {
    if (value.length > 200 && value.every((byte) => byte === 0)) return { $zeros: value.length };
    return { $bytes: Buffer.from(value).toString("base64") };
  }
  if (typeof value === "string" && value.length > 200) {
    const unit = Array.from(value)[0] ?? "";
    if (unit.repeat(Array.from(value).length) === value) return { $repeat: [unit, Array.from(value).length] };
  }
  if (Array.isArray(value)) return value.map(toWire);
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, toWire(item)]));
  return value === undefined ? null : value;
}

function fromWire(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(fromWire);
  if (value && typeof value === "object") {
    if ("$bytes" in value && typeof value.$bytes === "string")
      return new Uint8Array(Buffer.from(value.$bytes, "base64"));
    if ("$zeros" in value && typeof value.$zeros === "number") return new Uint8Array(value.$zeros);
    if ("$repeat" in value && Array.isArray(value.$repeat))
      return String(value.$repeat[0]).repeat(Number(value.$repeat[1]));
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, fromWire(item)]));
  }
  return value;
}

async function outcome(run: () => unknown): Promise<Record<string, unknown>> {
  try {
    return { result: toWire(await run()) };
  } catch (error) {
    return { error: error instanceof Error ? error.message : String(error), reference: errorReference(error) ?? null };
  }
}

const PARSERS: Record<string, (input: unknown) => unknown> = {
  voiceTranscription: inputs.parseVoiceTranscription,
  voiceRecording: inputs.parseVoiceRecording,
  voiceModelRequest: inputs.parseVoiceModelRequest,
  voiceSettings: inputs.parseVoiceSettings,
  voiceApiKey: inputs.parseVoiceApiKey,
  speechApiKey: inputs.parseSpeechApiKey,
  voiceStream: inputs.parseVoiceStream,
  voiceStreamAudio: inputs.parseVoiceStreamAudio,
  speechSettings: inputs.parseSpeechSettings,
  voiceLiveStart: agentRequest(inputs.parseVoiceLiveStart),
  voiceLiveStop: inputs.parseVoiceLiveStop,
  speechInput: inputs.parseSpeechInput,
  voiceServerConnection: inputs.parseVoiceServerConnection,
  voiceServerSave: inputs.parseVoiceServerSave,
};

const inputRecords = [];
for (const [parser, cases] of Object.entries(CASES.inputs as Record<string, unknown[]>)) {
  for (const input of cases) {
    inputRecords.push({ parser, input, ...(await outcome(() => PARSERS[parser]!(fromWire(input)))) });
  }
}

const SAMPLE_RATE = 16_000;
function lcg(seed: number) {
  let state = seed >>> 0;
  return () => {
    state = (state * 1_664_525 + 1_013_904_223) % 4_294_967_296;
    return state;
  };
}

function signal(spec: any): Float32Array {
  const total = spec.segments.reduce((sum, segment) => sum + Math.round(segment.seconds * SAMPLE_RATE), 0);
  const samples = new Float32Array(total);
  const next = lcg(spec.seed);
  let index = 0;
  for (const segment of spec.segments) {
    const count = Math.round(segment.seconds * SAMPLE_RATE);
    for (let offset = 0; offset < count; offset += 1, index += 1) {
      const random = next();
      if (segment.kind === "zero") continue;
      const noise = (random / 4_294_967_296 - 0.5) * 2 * spec.noise;
      let value = noise;
      if (segment.kind === "tone") {
        const phase = (offset % segment.period) / segment.period;
        value += (phase < 0.5 ? 4 * phase - 1 : 3 - 4 * phase) * segment.amplitude;
      }
      samples[index] = value;
    }
  }
  return samples;
}

const transcription = await hostExports("voice-transcription-host.ts", [
  "speechOnly",
  "splitIntoParts",
  "joinText",
  "toSamples",
  "withEndSilence",
  "WINDOWED_PARTS",
  "TRANSDUCER_PARTS",
]);
const speechHost = await hostExports("voice-speech-host.ts", ["toPcm"]);

function ranges(base: Float32Array, parts: Float32Array[]): number[][] {
  return parts.map((part) => {
    const start = (part.byteOffset - base.byteOffset) / 4;
    return [start, start + part.length];
  });
}

const signalRecords = CASES.signals.map((spec: any) => {
  const recording = signal(spec);
  const speech: Float32Array | undefined = transcription.speechOnly(recording);
  const whisperBase = speech ?? recording;
  return {
    name: spec.name,
    samples: recording.length,
    speech: speech ? ranges(recording, [speech])[0] : null,
    whisperParts: ranges(recording, transcription.splitIntoParts(whisperBase, transcription.WINDOWED_PARTS)),
    transducerParts: ranges(recording, transcription.splitIntoParts(recording, transcription.TRANSDUCER_PARTS)),
  };
});

const sampleRecords = CASES.samples.map(({ bytes, seed, leadingSilence }: any) => {
  const next = lcg(seed);
  const pcm = new Uint8Array(bytes);
  for (let index = 0; index < bytes; index += 1) pcm[index] = next() >>> 24;
  return {
    pcm: Buffer.from(pcm).toString("base64"),
    leadingSilence,
    samples: Array.from(transcription.toSamples(pcm, leadingSilence) as Float32Array),
  };
});

const pcmRecords = CASES.pcm.map((values: number[]) => ({
  values,
  pcm: Buffer.from(speechHost.toPcm(new Float32Array(values)) as Uint8Array).toString("base64"),
}));

const joinRecords = CASES.joins.map(([left, right]: string[]) => ({
  left,
  right,
  joined: transcription.joinText(left, right),
}));

const contract = {
  defaultVoiceSettings: CASES.locales.map((locale) => ({ locale, settings: defaultVoiceSettings(locale) })),
  modelLanguage: VOICE_MODELS.flatMap((model) =>
    CASES.languages.map((language) => ({ modelId: model.id, language, used: modelLanguage(model, language as never) })),
  ),
  defaultSpeechSettings: DEFAULT_SPEECH_SETTINGS,
  liveVoiceOf: CASES.liveVoices.map((settings) => ({
    settings,
    voice: liveVoiceOf({ ...DEFAULT_SPEECH_SETTINGS, ...settings } as never),
  })),
  modelLists: CASES.modelLists.map((body) => ({ body, lists: voiceServerModelLists(body) })),
  voiceNames: CASES.voiceNames.map((body) => ({ body, names: voiceServerVoiceNames(body) })),
  shortModels: CASES.shortModels.map((model) => ({ model, short: shortVoiceServerModel(model) })),
  hosts: CASES.hosts.map((address) => ({ address, host: voiceServerHost(address) })),
  wavs: CASES.wavs.map((wav) => {
    const bytes = new Uint8Array(Buffer.from(wav, "base64"));
    const decoded = decodeVoiceServerWav(bytes);
    return {
      wav,
      decoded: decoded ? { pcm: Buffer.from(decoded.pcm).toString("base64"), sampleRate: decoded.sampleRate } : null,
    };
  }),
  encodedWavs: CASES.encodedWavs.map(({ pcm, sampleRate }) => ({
    pcm,
    sampleRate,
    wav: Buffer.from(encodeVoiceServerWav(new Uint8Array(Buffer.from(pcm, "base64")), sampleRate)).toString("base64"),
  })),
};

function fakeCipher(state: { persist: boolean }) {
  return {
    canPersist: () => state.persist,
    encrypt: (value: string) => Buffer.concat([Buffer.from("enc:"), Buffer.from(value, "utf8").reverse()]),
    decrypt: (value: Buffer) => {
      if (!value.subarray(0, 4).equals(Buffer.from("enc:"))) throw new Error("Cannot decrypt.");
      return Buffer.from(value.subarray(4)).reverse().toString("utf8");
    },
  };
}

const storeRecords = [];
for (const testCase of CASES.stores as any[]) {
  const folder = mkdtempSync(join(scratch, "store-"));
  const path = join(folder, "store.json");
  if (testCase.file !== null) writeFileSync(path, testCase.file);
  const read = () => {
    try {
      return readFileSync(path, "utf8");
    } catch {
      return null;
    }
  };
  const record: Record<string, unknown> = { ...testCase };
  if (testCase.store === "voice") {
    const store = new VoicePreferenceStore(path, () => defaultVoiceSettings(testCase.locale ?? "en-US"));
    record.load = await outcome(() => Effect.runPromise(store.load()));
    record.loaded = store.get();
    if (testCase.set !== undefined) {
      record.changed = await outcome(() => Effect.runPromise(store.set(testCase.set as never)));
      record.after = store.get();
    }
  } else if (testCase.store === "speech") {
    const store = new SpeechPreferenceStore(path);
    record.load = await outcome(() => Effect.runPromise(store.load()));
    record.loaded = store.get();
    if (testCase.set !== undefined) {
      record.changed = await outcome(() => Effect.runPromise(store.set(testCase.set as never)));
      record.after = store.get();
    }
  } else if (testCase.store === "server") {
    const store = createVoiceServerPreferenceStore(path);
    record.load = await outcome(() => Effect.runPromise(store.load()));
    record.loaded = store.get();
    if (testCase.set !== undefined) {
      record.changed = await outcome(() => Effect.runPromise(store.update(() => testCase.set as never)));
      record.after = store.get();
    }
  } else {
    const cipherState = { persist: testCase.persist ?? true };
    const store = new VoiceApiKeyStore({ path, cipher: fakeCipher(cipherState) });
    record.load = await outcome(() => Effect.runPromise(store.load()));
    record.loaded = store.get();
    if (testCase.set !== undefined) {
      record.changed = await outcome(() =>
        Effect.runPromise(store.set(testCase.set as never)).catch((cause) => {
          throw savedKeyError(cause?.cause ?? cause, "groq");
        }),
      );
      record.after = store.get();
    }
  }
  record.fileAfter = read();
  storeRecords.push(record);
}

writeFileSync(join(fixtures, "ts-voice-inputs.json"), `${JSON.stringify(inputRecords, null, 2)}\n`);
writeFileSync(
  join(fixtures, "ts-voice-host.json"),
  `${JSON.stringify({ signals: signalRecords, samples: sampleRecords, pcm: pcmRecords, joins: joinRecords }, null, 2)}\n`,
);
writeFileSync(join(fixtures, "ts-voice-contract.json"), `${JSON.stringify(contract, null, 2)}\n`);
writeFileSync(join(fixtures, "ts-voice-stores.json"), `${JSON.stringify(storeRecords, null, 2)}\n`);
rmSync(scratch, { recursive: true, force: true });
