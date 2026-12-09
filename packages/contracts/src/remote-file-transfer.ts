export const REMOTE_FILE_TRANSFER_PATH = "codebot-files";
export const REMOTE_FILE_CHUNK_BYTES = 1_048_576;
export const REMOTE_FILE_MAX_FILE_BYTES = 4 * 1024 ** 3;
export const REMOTE_FILE_MAX_DROP_BYTES = 20 * 1024 ** 3;
export const REMOTE_FILE_MAX_SESSION_BYTES = 50 * 1024 ** 3;
export const REMOTE_FILE_MAX_DROP_FILES = 5_000;
export const REMOTE_FILE_MAX_ACTIVE_UPLOADS = 3;
export const REMOTE_FILE_MAX_DEPTH = 20;
export const REMOTE_FILE_MAX_PATH_LENGTH = 1_024;
export const REMOTE_FILE_MAX_SEGMENT_BYTES = 200;
export const REMOTE_FILE_RECEIVE_FOLDER = "CodeBot Received";

export const REMOTE_FILE_ERROR_CODES = [
  "too_large",
  "disabled",
  "bad_name",
  "bad_request",
  "disk_full",
  "offset_mismatch",
  "expired",
  "rate_limited",
  "failed",
] as const;
export type RemoteFileErrorCode = (typeof REMOTE_FILE_ERROR_CODES)[number];

export interface RemoteFileTransferConfig {
  enabled: boolean;
  chunkBytes: number;
  maxFileBytes: number;
  maxDropBytes: number;
  maxDropFiles: number;
}

export interface RemoteFileUploadStart {
  name: string;
  size: number;
  mtimeMs?: number;
  sha256?: string;
  conflict: "rename" | "skip";
  folderId?: string;
  relPath?: string;
}

export interface RemoteFileUploadStarted {
  uploadId: string;
  chunkBytes: number;
  receivedBytes: number;
  finalName: string;
  skipped?: boolean;
}

export interface RemoteFileUploadStatus {
  receivedBytes: number;
  size: number;
  state: "open" | "finished" | "cancelled" | "failed";
}

export interface RemoteFileUploadDone {
  finalName: string;
  bytes: number;
}

export interface RemoteFileErrorBody {
  code: RemoteFileErrorCode;
  receivedBytes?: number;
}

export interface RemoteFileBridgeRequest {
  source: "codebot";
  type: "file-fetch";
  id: string;
  method: "GET" | "POST" | "PUT" | "DELETE";
  path: string;
  body?: Blob | string;
  contentType?: string;
}
export interface RemoteFileBridgeCancel {
  source: "codebot";
  type: "file-fetch-cancel";
  id: string;
}
export interface RemoteFileBridgeResponse {
  source: "codebot-moonlight";
  type: "file-fetch-result";
  sessionId: string;
  id: string;
  status: number;
  body: string;
}
