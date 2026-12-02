import { migration as migration0001 } from "./0001-projects";
import { migration as migration0002 } from "./0002-edit-access-level";
import { migration as migration0003 } from "./0003-agent-workspaces";
import type { ProjectMigration } from "./migration";

export const PROJECT_MIGRATIONS: readonly ProjectMigration[] = [migration0001, migration0002, migration0003];
