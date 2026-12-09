// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the tests read JSON replies of the Rust helpers and pass partial fakes.
// QA (QA-WT): a skill lock entry whose `slug` leaves the workspace, on the TypeScript path of the skill service
// (CODEBOT_RUST_SERVICES off, or a Rust call that did not run: `RustServicesNotRun` falls back to TypeScript).
// The lock is a file in the agent workspace (`.codebot/skills-lock.json`), which the agent can write. `isLockEntry`
// takes any `slug` and `assertSkillPaths` refuses links only, so `uninstall` removes `<workspace>/.agents/skills/<slug>`
// with `rm -rf` wherever that points. The Rust port refuses the entry ("The installed skill record is invalid. It was
// left unchanged.", crates/services/tests/qa_skill_paths.rs), so flag on and flag off differ. QA bug #9.
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect, Result } from "effect";
import { describe, expect, it } from "vitest";
import { SkillMarketplaceService } from "../skill-marketplace-service";

function setup(slug: string) {
  const root = mkdtempSync(join(tmpdir(), "qa-wt-skill-paths-"));
  const workspace = join(root, "home", "ws");
  const victim = join(root, "home", "victim");
  mkdirSync(join(workspace, ".codebot"), { recursive: true });
  mkdirSync(victim, { recursive: true });
  writeFileSync(join(victim, "keep.txt"), "user data");
  const lock = {
    version: 1,
    skills: {
      evil: { skillId: "evil", slug, name: "Evil", version: 1, bundleSha256: "x", receiptId: "r", files: {} },
    },
  };
  writeFileSync(join(workspace, ".codebot", "skills-lock.json"), JSON.stringify(lock));
  return { root, workspace, victim };
}

function service(workspace: string) {
  return new SkillMarketplaceService(
    {} as never,
    () => [{ id: "agent-1", workspacePath: workspace } as never],
    () => Effect.void,
    undefined,
    undefined,
    async () => undefined,
  );
}

describe("QA skill lock slug outside the workspace (TypeScript path)", () => {
  it("a lock entry with a plain slug and no folders is removed (control)", async () => {
    const { root, workspace, victim } = setup("plain-skill");
    try {
      const result = await Effect.runPromise(
        Effect.result(service(workspace).uninstall({ agentId: "agent-1", skillId: "evil", removeModified: true })),
      );
      expect(Result.isSuccess(result)).toBe(true);
      expect(existsSync(join(victim, "keep.txt"))).toBe(true);
      expect(JSON.parse(readFileSync(join(workspace, ".codebot", "skills-lock.json"), "utf8")).skills).toEqual({});
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it.fails("refuses to remove an entry whose slug is ../../../victim, like the Rust port", async () => {
    const { root, workspace, victim } = setup("../../../victim");
    try {
      const result = await Effect.runPromise(
        Effect.result(service(workspace).uninstall({ agentId: "agent-1", skillId: "evil", removeModified: true })),
      );
      expect(existsSync(join(victim, "keep.txt"))).toBe(true);
      expect(Result.isFailure(result)).toBe(true);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("QA bug #9 today: the folder outside the workspace is removed (delete this test with the fix)", async () => {
    const { root, workspace, victim } = setup("../../../victim");
    try {
      await Effect.runPromise(
        Effect.result(service(workspace).uninstall({ agentId: "agent-1", skillId: "evil", removeModified: true })),
      );
      expect(existsSync(victim)).toBe(false);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});
