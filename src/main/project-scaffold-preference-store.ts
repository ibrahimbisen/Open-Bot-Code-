import {
  DEFAULT_PROJECT_SCAFFOLD,
  decodeProjectScaffoldSetting,
  type ProjectScaffoldSetting,
} from "@codebot/contracts/ipc";
import { isDynamicRecord } from "@codebot/contracts/runtime-values";
import { Effect } from "effect";
import { PreferenceStore } from "./preference-file";

export const PROJECT_SCAFFOLD_PREFERENCE_FILE = "codebot-project-scaffold-v1.json";

type ProjectScaffoldPreferenceStore = PreferenceStore<ProjectScaffoldSetting>;

export function createProjectScaffoldPreferenceStore(path: string): ProjectScaffoldPreferenceStore {
  return new PreferenceStore({
    path,
    defaultValue: DEFAULT_PROJECT_SCAFFOLD,
    decode: (parsed) => (isDynamicRecord(parsed) && parsed.version === 1 ? savedSetting(parsed) : null),
  });
}

function savedSetting(value: unknown): ProjectScaffoldSetting | null {
  try {
    return decodeProjectScaffoldSetting(value);
  } catch {
    return null;
  }
}

export type ProjectScaffoldControl = ReturnType<typeof projectScaffoldControl>;

export function projectScaffoldControl(store: ProjectScaffoldPreferenceStore) {
  return {
    get: (): ProjectScaffoldSetting => store.get(),
    set: Effect.fn("ProjectScaffold.set")(function* (setting: ProjectScaffoldSetting) {
      return yield* store.update(() => decodeProjectScaffoldSetting(setting));
    }),
  };
}
