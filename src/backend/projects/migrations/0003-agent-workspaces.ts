import type { ProjectMigration } from "./migration";

const AGENT_WORKSPACES_SQL = `
  ALTER TABLE cb_projects ADD COLUMN agent_workspaces_json TEXT NOT NULL DEFAULT '{}'
    CHECK(json_valid(agent_workspaces_json) AND json_type(agent_workspaces_json) = 'object');
`;

export const migration: ProjectMigration = {
  version: 3,
  name: "agent-workspaces",
  up: (db) => db.exec(AGENT_WORKSPACES_SQL),
};
