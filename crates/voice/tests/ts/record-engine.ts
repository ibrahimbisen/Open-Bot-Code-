import { createHash } from "node:crypto";
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const [runtime, whisper, supertonic, audio] = process.argv.slice(2);
if (!runtime || !whisper || !supertonic || !audio) {
  console.error("usage: record-engine.ts <runtime> <whisper model> <supertonic model> <audio folder>");
  process.exit(2);
}
const root = resolve(import.meta.dirname, "../../../..");
const scratch = mkdtempSync(join(tmpdir(), "voice-engine-"));

interface HostAnswer {
  readonly id?: number;
  readonly text?: string;
  readonly speech?: boolean;
  readonly error?: string;
  readonly pcm?: Uint8Array;
  readonly sampleRate?: number;
}

interface HostRequest {
  readonly id: number;
  readonly addonPath: string;
  readonly speechDetector?: string;
  readonly pcm?: Uint8Array;
  readonly modelDirectory?: string;
  readonly engine?: string;
  readonly language?: string;
  readonly leadingSilenceSamples?: number;
  readonly numThreads?: number;
  readonly sessionConfig?: string;
  readonly text?: string;
  readonly speakerId?: number;
  readonly loadOnly?: boolean;
}

type Accept = (value: HostRequest, respond: (answer: HostAnswer) => void) => void;

async function host(file: string): Promise<Accept> {
  const source = readFileSync(join(root, "src/main", file), "utf8");
  const copy = join(scratch, file);
  writeFileSync(copy, `${source}\nexport { accept };\n`);
  return (await import(copy)).accept;
}

function ask(accept: Accept, request: HostRequest): Promise<HostAnswer> {
  return new Promise((done) => accept(request, done));
}

const addonPath = join(runtime, "sherpa-onnx.node");
const speechDetector = join(runtime, "silero_vad_v5.onnx");
const transcribe = await host("voice-transcription-host.ts");
const speak = await host("voice-speech-host.ts");
const sha256 = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex");

const recordings = [];
let id = 1;
for (const name of readdirSync(audio)
  .filter((file) => file.endsWith(".wav"))
  .sort()) {
  const wav = new Uint8Array(readFileSync(join(audio, name)));
  const pcm = wav.slice(44);
  const speech = await ask(transcribe, { id: id++, addonPath, speechDetector, pcm });
  const transcriptions = [];
  for (const language of ["en", ""]) {
    const answer = await ask(transcribe, {
      id: id++,
      addonPath,
      modelDirectory: whisper,
      engine: "whisper",
      language,
      leadingSilenceSamples: 0,
      numThreads: 4,
      sessionConfig: "",
      speechDetector,
      pcm,
    });
    transcriptions.push({ language, answer: { ...answer, id: undefined } });
  }
  recordings.push({ name, sha256: sha256(wav), speech: speech.speech, transcriptions });
}

const voices = [];
for (const [text, language, speakerId] of [
  ["Hello from the voice test.", "en", 0],
  ["Guten Tag.", "de", 6],
  ["Xin chào.", "vi", 3],
] as const) {
  const runs = [];
  for (let run = 0; run < 2; run += 1) {
    const answer = await ask(speak, {
      id: id++,
      addonPath,
      modelDirectory: supertonic,
      text,
      language,
      speakerId,
      loadOnly: false,
      numThreads: 4,
      sessionConfig: "no-arena.cfg",
    });
    runs.push(
      answer.error
        ? { error: answer.error }
        : {
            sha256: sha256(answer.pcm ?? new Uint8Array()),
            bytes: answer.pcm?.byteLength ?? 0,
            sampleRate: answer.sampleRate,
          },
    );
  }
  voices.push({ text, language, speakerId, runs });
}
const loadOnly = await ask(speak, {
  id: id++,
  addonPath,
  modelDirectory: supertonic,
  text: "",
  language: "en",
  speakerId: 0,
  loadOnly: true,
  numThreads: 4,
  sessionConfig: "no-arena.cfg",
});
const missingModel = await ask(transcribe, {
  id: id++,
  addonPath,
  modelDirectory: join(scratch, "missing"),
  engine: "nemo-transducer",
  language: "",
  leadingSilenceSamples: 0,
  numThreads: 4,
  sessionConfig: "no-arena.cfg",
  speechDetector,
  pcm: new Uint8Array(3200),
});
const missingRuntime = await ask(transcribe, {
  id: id++,
  addonPath: join(scratch, "missing.node"),
  modelDirectory: whisper,
  engine: "whisper",
  language: "en",
  leadingSilenceSamples: 0,
  numThreads: 4,
  sessionConfig: "",
  speechDetector: "",
  pcm: new Uint8Array(3200),
});

writeFileSync(
  resolve(import.meta.dirname, "../fixtures/ts-voice-engine.json"),
  `${JSON.stringify(
    {
      recordings,
      voices,
      loadOnly: { bytes: loadOnly.pcm?.byteLength ?? 0, sampleRate: loadOnly.sampleRate },
      missingModel: missingModel.error,
      missingRuntime: missingRuntime.error,
    },
    null,
    2,
  )}\n`,
);
rmSync(scratch, { recursive: true, force: true });
process.exit(0);
