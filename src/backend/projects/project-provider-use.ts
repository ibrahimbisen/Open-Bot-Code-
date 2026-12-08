import type { ProjectProviderUse } from "@codebot/contracts/ipc";
import type { Effect } from "effect";

export interface ProjectProviderUseStore {
  get(projectId: string): ProjectProviderUse | undefined;
  set(projectId: string, use: ProjectProviderUse | null): Effect.Effect<void, { readonly cause: unknown }>;
}
