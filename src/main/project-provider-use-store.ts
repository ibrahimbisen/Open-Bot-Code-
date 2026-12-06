import { isProjectProviderUse, type ProjectProviderUse } from "@codebot/contracts/ipc";
import { isDynamicRecord } from "@codebot/contracts/runtime-values";
import { Effect } from "effect";
import type { ProjectProviderUseStore } from "../backend/projects/project-provider-use";
import { PreferenceStore } from "./preference-file";

interface StoredProjectProviderUse {
  projects: Record<string, ProjectProviderUse>;
}

function decode(parsed: unknown): StoredProjectProviderUse | null {
  if (!isDynamicRecord(parsed) || parsed.version !== 1 || !isDynamicRecord(parsed.projects)) return null;
  const projects: Record<string, ProjectProviderUse> = {};
  for (const [projectId, use] of Object.entries(parsed.projects))
    if (isProjectProviderUse(use)) projects[projectId] = use;
  return { projects };
}

function isEmpty(use: ProjectProviderUse): boolean {
  return (
    Object.keys(use.providers).length === 0 &&
    Object.values(use.offAccounts).every((accounts) => (accounts ?? []).length === 0)
  );
}

export function createProjectProviderUseStore(path: string): ProjectProviderUseStore & {
  load: PreferenceStore<StoredProjectProviderUse>["load"];
} {
  const store = new PreferenceStore<StoredProjectProviderUse>({ path, defaultValue: { projects: {} }, decode });
  return {
    load: () => store.load(),
    get: (projectId) => store.get().projects[projectId],
    set: (projectId, use) =>
      store
        .update(({ projects }) => {
          const { [projectId]: _previous, ...rest } = projects;
          return { projects: use && !isEmpty(use) ? { ...rest, [projectId]: use } : rest };
        })
        .pipe(Effect.asVoid),
  };
}
