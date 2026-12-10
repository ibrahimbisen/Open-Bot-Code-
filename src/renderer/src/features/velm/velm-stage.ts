import { isDynamicRecord, isNumber, isString } from "@codebot/contracts/runtime-values";

export const VELM_STAGE_FOLDER = "velm";
export const VELM_STAGE_MANIFEST = "codebot-velm.json";
export const VELM_STAGE_KIND = "codebot-velm-stage";
export const VELM_STAGE_VERSION = 1;
export const VELM_STAGE_ENTRY = "boards.html";
export const VELM_STAGE_REQUIRED_FILES = [
  VELM_STAGE_ENTRY,
  "index.html",
  "embed.js",
  "vellum_web.js",
  "vellum_web_bg.wasm",
] as const;

export const VELM_PAGE_POLICY = [
  "default-src 'self'",
  "script-src 'self' 'wasm-unsafe-eval'",
  "style-src 'self' 'unsafe-inline'",
  "img-src 'self' data: blob: https:",
  "font-src 'self'",
  "connect-src 'self' blob: data: http://127.0.0.1:* http://localhost:*",
  "frame-src 'self'",
  "object-src 'none'",
  "base-uri 'none'",
  "form-action 'none'",
].join("; ");

export interface VelmStageFile {
  readonly path: string;
  readonly bytes: number;
  readonly sha256: string;
}

export interface VelmStageManifest {
  readonly kind: typeof VELM_STAGE_KIND;
  readonly version: typeof VELM_STAGE_VERSION;
  readonly entry: string;
  readonly velmCommit: string | null;
  readonly files: readonly VelmStageFile[];
}

export function velmStagePath(file: string): string {
  return `/${VELM_STAGE_FOLDER}/${file}`;
}

function isStageFile(value: unknown): value is VelmStageFile {
  return (
    isDynamicRecord(value) &&
    isString(value.path) &&
    isNumber(value.bytes) &&
    isString(value.sha256) &&
    /^[0-9a-f]{64}$/u.test(value.sha256)
  );
}

export function isVelmStageManifest(value: unknown): value is VelmStageManifest {
  if (!isDynamicRecord(value)) return false;
  if (value.kind !== VELM_STAGE_KIND || value.version !== VELM_STAGE_VERSION || value.entry !== VELM_STAGE_ENTRY) {
    return false;
  }
  if (value.velmCommit !== null && !isString(value.velmCommit)) return false;
  const files = value.files;
  if (!Array.isArray(files) || !files.every(isStageFile)) return false;
  return VELM_STAGE_REQUIRED_FILES.every((required) => files.some((file) => file.path === required));
}
