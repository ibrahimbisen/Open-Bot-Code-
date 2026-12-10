// @vitest-environment node

import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { AgentSummary } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { afterAll, describe, expect, it } from "vitest";
import { localWorkspaceAccess } from "./agent-service";
import { listWorkspaceDirectory, resolveWorkspaceFile } from "./workspace-paths";

const base = join("/Users/ibrahimbisen/OBC-Finish/data/w17b");
mkdirSync(base, { recursive: true });
const root = mkdtempSync(join(base, "access-"));
const workspace = join(root, "workspace");
const added = join(root, "added");
const outside = join(root, "outside");
for (const folder of [workspace, added, outside]) mkdirSync(folder, { recursive: true });
writeFileSync(join(workspace, "in.txt"), "in");
writeFileSync(join(added, "added.txt"), "added");
writeFileSync(join(outside, "secret.txt"), "secret");

// An agent without a folder lock: before W-17 it had `allowOutside: true` on these calls.
function agentWith(fields: { id: string; workspacePath: string; additionalFolders: string[] }): AgentSummary {
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: the access check reads only these three fields
  return fields as AgentSummary;
}
const agent = agentWith({ id: "w17b-agent", workspacePath: workspace, additionalFolders: [added] });

afterAll(() => rmSync(root, { recursive: true, force: true }));

describe("W-17 item 2: preview, open and list of workspace files", () => {
  it("never allows outside, even without a folder lock", () => {
    expect(localWorkspaceAccess(agent).allowOutside).toBe(false);
  });

  it("refuses a file outside the workspace and the added folders", async () => {
    const found = await Effect.runPromiseExit(
      resolveWorkspaceFile(agent, join(outside, "secret.txt"), localWorkspaceAccess(agent)),
    );
    expect(found._tag).toBe("Failure");
    const listed = await Effect.runPromiseExit(listWorkspaceDirectory(agent, outside, localWorkspaceAccess(agent)));
    expect(listed._tag).toBe("Failure");
  });

  it("still opens the workspace and an added folder", async () => {
    const access = localWorkspaceAccess(agent);
    const inside = await Effect.runPromise(resolveWorkspaceFile(agent, join(workspace, "in.txt"), access));
    expect(inside.name).toBe("in.txt");
    const extra = await Effect.runPromise(resolveWorkspaceFile(agent, join(added, "added.txt"), access));
    expect(extra.name).toBe("added.txt");
  });
});
