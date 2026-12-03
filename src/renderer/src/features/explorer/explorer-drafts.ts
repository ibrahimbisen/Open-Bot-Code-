import type { ExplorerFile, ExplorerFileVersion } from "@codebot/contracts/ipc";

export interface ExplorerDraft {
  path: string;
  name: string;
  file: ExplorerFile;
  content: string;
  saved: string;
  version: ExplorerFileVersion | null;
}

export const explorerDrafts = new Map<string, ExplorerDraft>();
