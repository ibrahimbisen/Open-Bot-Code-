// biome-ignore-all lint: generator script, run by hand with bun.
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { SPEECH_MODEL, VOICE_MODELS } from "../../../packages/contracts/src/ipc-voice";
import {
  PARAKEET_MODEL_DIRECTORY,
  PARAKEET_MODEL_FILES,
  PARAKEET_UNIFIED_MODEL_DIRECTORY,
  PARAKEET_UNIFIED_MODEL_FILES,
  SUPERTONIC_MODEL_DIRECTORY,
  SUPERTONIC_MODEL_FILES,
} from "../../../packages/contracts/src/speech-models";
import { en } from "../../../packages/i18n/src/messages/en/index";
import { source } from "../../../packages/i18n/src/messages/en/source";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const repo = join(root, "..", "..");

const PREFIXES = ["error.voice."] as const;
const KEYS = [
  "error.app.notReady",
  "error.app.secretStorageUnavailable",
  "error.provider.apiKeyTooLong",
  "error.provider.baseUrlCredentials",
  "error.provider.baseUrlInvalid",
  "error.provider.baseUrlProtocol",
  "error.provider.discoveryHttp",
  "error.provider.discoveryInvalid",
  "error.provider.discoveryRedirect",
  "error.provider.discoveryTimeout",
  "error.provider.discoveryUnreachable",
  "error.provider.keyInvalidCharacters",
  "error.provider.keyRequired",
  "error.provider.keyTooLong",
  "error.team.liveVoiceUnsupported",
] as const;

const catalog = { ...(en as Record<string, unknown>), ...(source as Record<string, unknown>) };
const texts: Record<string, string> = {};
const keys = [...KEYS, ...Object.keys(catalog).filter((key) => PREFIXES.some((prefix) => key.startsWith(prefix)))];
for (const key of [...new Set(keys)].sort()) {
  const text = catalog[key];
  if (typeof text !== "string") throw new Error(`no plain source text for ${key}`);
  texts[key] = text;
}
writeFileSync(join(root, "src", "data", "text.json"), `${JSON.stringify(texts, null, 2)}\n`);

interface ModelFile {
  name: string;
  url: string;
  bytes: number;
  sha256: string;
}

function filesIn(text: string, listName: string): { directory: string; files: ModelFile[] } {
  const constants = new Map<string, string>();
  for (const found of text.matchAll(/const ([A-Z_]+) = "([^"]+)";/gu)) constants.set(found[1], found[2]);
  for (const found of text.matchAll(/const ([A-Z_]+) = `([^`]+)`;/gu))
    constants.set(
      found[1],
      found[2].replaceAll(/\$\{([A-Z_]+)\}/gu, (_all, name) => constants.get(name) ?? "?"),
    );
  const start = text.indexOf(`const ${listName}: readonly VoiceModelFile[] = [`);
  if (start < 0) throw new Error(`no list ${listName}`);
  const body = text.slice(start, text.indexOf("];", start));
  const files: ModelFile[] = [];
  for (const found of body.matchAll(
    /name: "([^"]+)",\s*url: `\$\{([A-Z_]+)\}\/([^`]+)`,\s*bytes: ([0-9_]+),\s*sha256: "([0-9a-f]{64})"/gu,
  )) {
    const base = constants.get(found[2]);
    if (!base) throw new Error(`no base ${found[2]}`);
    files.push({
      name: found[1],
      url: `${base}/${found[3]}`,
      bytes: Number(found[4].replaceAll("_", "")),
      sha256: found[5],
    });
  }
  const directoryName = `${listName.replace(/_FILES$/u, "")}_DIRECTORY`;
  const directory = constants.get(directoryName);
  if (!directory) throw new Error(`no directory ${directoryName}`);
  return { directory, files };
}

const service = readFileSync(join(repo, "src", "main", "voice-model-service.ts"), "utf8");
const bark = filesIn(service, "BARK_PLUS_MODEL_FILES");
const whisper = filesIn(service, "WHISPER_TURBO_MODEL_FILES");
const cohere = filesIn(service, "COHERE_TRANSCRIBE_MODEL_FILES");
const retired = service.match(/RETIRED_MODEL_FILES[^=]*= \{\s*"whisper-turbo": \["([^"]+)"\],\s*\};/u);
if (!retired) throw new Error("no retired files");

const models = {
  "parakeet-tdt-0.6b-v3": { directory: PARAKEET_MODEL_DIRECTORY, files: PARAKEET_MODEL_FILES, retired: [] },
  "parakeet-unified-en-0.6b": {
    directory: PARAKEET_UNIFIED_MODEL_DIRECTORY,
    files: PARAKEET_UNIFIED_MODEL_FILES,
    retired: [],
  },
  "bark-3.0-plus": { ...bark, retired: [] },
  "whisper-turbo": { ...whisper, retired: [retired[1]] },
  "cohere-transcribe-03-2026": { ...cohere, retired: [] },
  "supertonic-3": { directory: SUPERTONIC_MODEL_DIRECTORY, files: SUPERTONIC_MODEL_FILES, retired: [] },
};

for (const [id, model] of Object.entries(models)) {
  const total = model.files.reduce((sum, file) => sum + file.bytes, 0);
  const declared = id === SPEECH_MODEL.id ? SPEECH_MODEL.bytes : VOICE_MODELS.find((entry) => entry.id === id);
  const bytes = typeof declared === "number" ? declared : declared?.kind === "local" ? declared.bytes : -1;
  if (total !== bytes) throw new Error(`${id}: the files have ${total} bytes, the contract says ${bytes}`);
}

writeFileSync(join(root, "src", "data", "models.json"), `${JSON.stringify(models, null, 2)}\n`);
console.log(`wrote ${Object.keys(texts).length} texts and ${Object.keys(models).length} models`);
