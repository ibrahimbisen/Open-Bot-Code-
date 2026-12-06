import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { chmod, mkdir, mkdtemp, readFile, realpath, rename, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
  type ExplorerGitStatus,
  type ExplorerScope,
  isExplorerGitCommitFiles,
  isExplorerGitDiff,
  isExplorerGitLog,
  isExplorerGitStatus,
} from "@codebot/contracts/ipc";
import { createExplorerGit } from "../src/main/explorer/explorer-git";
import { resolveRoots } from "../src/main/explorer/explorer-paths";
import { createExplorerService } from "../src/main/explorer/explorer-service";
import { layoutGitGraph } from "../src/renderer/src/features/explorer/explorer-git-graph";

const OUT = resolve(import.meta.dirname, "../.codebot-build/explorer-git-e2e");
const SCOPE: ExplorerScope = { agentId: "agent-git-e2e" };

interface Check {
  name: string;
  passed: boolean;
  detail?: unknown;
  error?: string;
}

const report: { passed: boolean; platform: string; checks: Check[]; skipped: string[] } = {
  passed: false,
  platform: process.platform,
  checks: [],
  skipped: [],
};

async function makeRepository(folder: string, file: string, content: string): Promise<void> {
  await mkdir(folder, { recursive: true });
  gitIn(folder, "init", "-q", "-b", "main");
  await writeFile(join(folder, file), content);
  gitIn(folder, "add", "-A");
  gitIn(folder, "commit", "-q", "-m", `Add ${file}`);
}

async function eventLoopGap<Value>(work: () => Promise<Value>): Promise<{ value: Value; gapMs: number }> {
  let last = performance.now();
  let gapMs = 0;
  const ticker = setInterval(() => {
    const now = performance.now();
    gapMs = Math.max(gapMs, now - last);
    last = now;
  }, 10);
  try {
    return { value: await work(), gapMs };
  } finally {
    clearInterval(ticker);
  }
}

async function check(name: string, run: () => Promise<unknown>): Promise<void> {
  try {
    const detail = await run();
    report.checks.push({ name, passed: true, ...(detail === undefined ? {} : { detail }) });
    process.stdout.write(`ok   ${name}\n`);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    report.checks.push({ name, passed: false, error: message });
    process.stdout.write(`FAIL ${name}\n     ${message.split("\n").join("\n     ")}\n`);
  }
}

const base = await realpath(await mkdtemp(join(tmpdir(), "codebot-explorer-git-")));
const repo = join(base, "repo");
const plain = join(base, "plain");
const outside = join(base, "outside");

function commitAt(cwd: string, seconds: number, ...args: string[]): void {
  const date = `${1_700_000_000 + seconds * 60} +0000`;
  execFileSync(
    "git",
    [
      "-c",
      "user.name=Test",
      "-c",
      "user.email=test@example.invalid",
      "-c",
      "commit.gpgsign=false",
      "commit",
      "-q",
      ...args,
    ],
    { cwd, windowsHide: true, env: { ...process.env, GIT_AUTHOR_DATE: date, GIT_COMMITTER_DATE: date } },
  );
}

function git(...args: string[]): string {
  return gitIn(repo, ...args);
}

function gitIn(cwd: string, ...args: string[]): string {
  return execFileSync(
    "git",
    [
      "-c",
      "user.name=Test",
      "-c",
      "user.email=test@example.invalid",
      "-c",
      "commit.gpgsign=false",
      "-c",
      "core.autocrlf=false",
      ...args,
    ],
    { cwd, encoding: "utf8", windowsHide: true },
  );
}

let folders: string[] = [repo];
const explorer = createExplorerService({
  folders: () => folders,
  trash: async () => undefined,
  reveal: () => undefined,
});

function byRelative(status: ExplorerGitStatus, relativePath: string) {
  return status.files.find((file) => file.relativePath === relativePath);
}

try {
  await mkdir(join(repo, "src"), { recursive: true });
  await mkdir(plain);
  await mkdir(outside);
  git("init", "-q", "-b", "main");
  await writeFile(join(repo, ".gitignore"), "ignored.log\nbuild/\n");
  await writeFile(join(repo, "src", "app.ts"), "export const one = 1;\n");
  await writeFile(join(repo, "src", "old-name.ts"), "export const keep = true;\nexport const more = 2;\n");
  await writeFile(join(repo, "src", "gone.ts"), "export const gone = 1;\n");
  await writeFile(join(repo, "logo.bin"), Buffer.from([0, 1, 2, 3, 0, 255]));
  git("add", "-A");
  git("commit", "-q", "-m", "First commit");
  await writeFile(join(repo, "src", "app.ts"), "export const one = 1;\nexport const two = 2;\n");
  git("commit", "-q", "-a", "-m", "Add two");
  git("tag", "v1");

  await writeFile(join(repo, "src", "app.ts"), "export const one = 1;\nexport const two = 3;\n");
  await rm(join(repo, "src", "gone.ts"));
  await rename(join(repo, "src", "old-name.ts"), join(repo, "src", "new-name.ts"));
  git("add", "src/new-name.ts", "src/old-name.ts");
  await writeFile(join(repo, "fresh.txt"), "new file\n");
  await writeFile(join(repo, "ignored.log"), "noise\n");
  await mkdir(join(repo, "build"));
  await writeFile(join(repo, "build", "out.js"), "x\n");
  await writeFile(join(repo, "logo.bin"), Buffer.from([0, 9, 9, 9, 0, 255]));

  await check("status lists new, changed, deleted, renamed and ignored files", async () => {
    const status = await explorer.git.status({ scope: SCOPE, root: repo, ignored: true });
    assert.ok(isExplorerGitStatus(status), "The status has an invalid shape.");
    assert.equal(status.state, "ready");
    assert.equal(status.branch?.name, "main");
    assert.equal(byRelative(status, "src/app.ts")?.worktree, "modified");
    assert.equal(byRelative(status, "src/gone.ts")?.worktree, "deleted");
    assert.equal(byRelative(status, "fresh.txt")?.worktree, "untracked");
    assert.equal(byRelative(status, "src/new-name.ts")?.index, "renamed");
    assert.equal(byRelative(status, "src/new-name.ts")?.originalPath, join(repo, "src", "old-name.ts"));
    assert.ok(byRelative(status, "ignored.log")?.worktree === "ignored", "ignored.log is not ignored.");
    assert.ok(
      status.files.some((file) => file.worktree === "ignored" && file.relativePath.startsWith("build")),
      "build/ is not ignored.",
    );
    return status.files.map((file) => `${file.relativePath}:${file.index ?? "-"}/${file.worktree ?? "-"}`);
  });

  await check("status without ignored files hides them", async () => {
    const status = await explorer.git.status({ scope: SCOPE, root: repo, ignored: false });
    assert.ok(!status.files.some((file) => file.worktree === "ignored"));
    assert.ok(status.files.length >= 4);
  });

  await check("log returns commits newest first with refs, and pages", async () => {
    const log = await explorer.git.log({ scope: SCOPE, root: repo, skip: 0, limit: 1 });
    assert.ok(isExplorerGitLog(log));
    assert.equal(log.commits.length, 1);
    assert.equal(log.commits[0]?.subject, "Add two");
    assert.ok(log.more, "The first page must say there is more.");
    assert.ok(log.commits[0]?.refs.some((ref) => ref.includes("main")));
    assert.ok(log.commits[0]?.refs.some((ref) => ref.includes("v1")));
    const next = await explorer.git.log({ scope: SCOPE, root: repo, skip: 1, limit: 5 });
    assert.equal(next.commits[0]?.subject, "First commit");
    assert.equal(next.more, false);
    assert.equal(next.commits[0]?.parents.length, 0);
  });

  await check("commit files list the changes of a commit and of a root commit", async () => {
    const log = await explorer.git.log({ scope: SCOPE, root: repo, skip: 0, limit: 5 });
    const [latest, first] = log.commits;
    assert.ok(latest && first);
    const latestFiles = await explorer.git.commitFiles({ scope: SCOPE, root: repo, hash: latest.hash });
    assert.ok(isExplorerGitCommitFiles(latestFiles));
    assert.deepEqual(
      latestFiles.files.map((file) => [file.relativePath, file.change]),
      [["src/app.ts", "modified"]],
    );
    const firstFiles = await explorer.git.commitFiles({ scope: SCOPE, root: repo, hash: first.hash });
    assert.ok(firstFiles.files.length >= 4);
    assert.ok(firstFiles.files.every((file) => file.change === "added"));
  });

  await check("diff of a working file compares HEAD with the disk", async () => {
    const diff = await explorer.git.diff({
      scope: SCOPE,
      root: repo,
      path: join(repo, "src", "app.ts"),
      hash: null,
      originalPath: null,
    });
    assert.ok(isExplorerGitDiff(diff));
    assert.equal(diff.original, "export const one = 1;\nexport const two = 2;\n");
    assert.equal(diff.modified, "export const one = 1;\nexport const two = 3;\n");
  });

  await check("diff covers a new file, a deleted file and a rename", async () => {
    const added = await explorer.git.diff({
      scope: SCOPE,
      root: repo,
      path: join(repo, "fresh.txt"),
      hash: null,
      originalPath: null,
    });
    assert.equal(added.original, null);
    assert.equal(added.modified, "new file\n");
    const removed = await explorer.git.diff({
      scope: SCOPE,
      root: repo,
      path: join(repo, "src", "gone.ts"),
      hash: null,
      originalPath: null,
    });
    assert.equal(removed.original, "export const gone = 1;\n");
    assert.equal(removed.modified, null);
    const renamed = await explorer.git.diff({
      scope: SCOPE,
      root: repo,
      path: join(repo, "src", "new-name.ts"),
      hash: null,
      originalPath: join(repo, "src", "old-name.ts"),
    });
    assert.equal(renamed.original, "export const keep = true;\nexport const more = 2;\n");
    assert.equal(renamed.modified, renamed.original);
  });

  await check("diff of a commit compares the parent with the commit", async () => {
    const log = await explorer.git.log({ scope: SCOPE, root: repo, skip: 0, limit: 1 });
    const hash = log.commits[0]?.hash ?? "";
    const diff = await explorer.git.diff({
      scope: SCOPE,
      root: repo,
      path: join(repo, "src", "app.ts"),
      hash,
      originalPath: null,
    });
    assert.equal(diff.original, "export const one = 1;\n");
    assert.equal(diff.modified, "export const one = 1;\nexport const two = 2;\n");
  });

  await check("diff of a binary file has no text", async () => {
    const diff = await explorer.git.diff({
      scope: SCOPE,
      root: repo,
      path: join(repo, "logo.bin"),
      hash: null,
      originalPath: null,
    });
    assert.equal(diff.binary, true);
    assert.equal(diff.original, null);
    assert.equal(diff.modified, null);
  });

  await check("a folder that is not a repository reports its state", async () => {
    folders = [plain];
    const status = await explorer.git.status({ scope: SCOPE, root: plain, ignored: false });
    assert.equal(status.state, "not-repository");
    const log = await explorer.git.log({ scope: SCOPE, root: plain, skip: 0, limit: 5 });
    assert.equal(log.state, "not-repository");
    folders = [repo];
  });

  await check("a root that is not a project folder is refused", async () => {
    await assert.rejects(
      explorer.git.status({ scope: SCOPE, root: outside, ignored: false }),
      /not in the folders of the project/u,
    );
    await assert.rejects(
      explorer.git.diff({
        scope: SCOPE,
        root: repo,
        path: join(outside, "x.txt"),
        hash: null,
        originalPath: null,
      }),
      /not in the folders of the project/u,
    );
  });

  const project = join(base, "project");
  const app = join(project, "app");
  await makeRepository(app, "main.ts", "export const app = 1;\n");
  await mkdir(join(project, "notes"));
  await writeFile(join(project, "notes", "todo.md"), "plain\n");
  await writeFile(join(app, "main.ts"), "export const app = 2;\n");

  await check("a project with its repository in a subfolder shows that repository", async () => {
    folders = [project];
    const status = await explorer.git.status({ scope: SCOPE, root: project, ignored: false });
    assert.ok(isExplorerGitStatus(status), "The status has an invalid shape.");
    assert.equal(status.state, "ready");
    assert.equal(status.root, project);
    assert.equal(status.repository, app);
    assert.deepEqual(status.repositories, [app]);
    assert.equal(byRelative(status, "main.ts")?.worktree, "modified");
    assert.equal(byRelative(status, "main.ts")?.path, join(app, "main.ts"));
    const log = await explorer.git.log({ scope: SCOPE, root: project, repository: app, skip: 0, limit: 5 });
    assert.equal(log.state, "ready");
    assert.equal(log.commits[0]?.subject, "Add main.ts");
    const hash = log.commits[0]?.hash ?? "";
    const files = await explorer.git.commitFiles({ scope: SCOPE, root: project, repository: app, hash });
    assert.deepEqual(
      files.files.map((file) => file.relativePath),
      ["main.ts"],
    );
    const diff = await explorer.git.diff({
      scope: SCOPE,
      root: project,
      repository: app,
      path: join(app, "main.ts"),
      hash: null,
      originalPath: null,
    });
    assert.equal(diff.original, "export const app = 1;\n");
    assert.equal(diff.modified, "export const app = 2;\n");
    const unchosen = await explorer.git.log({ scope: SCOPE, root: project, skip: 0, limit: 5 });
    assert.equal(unchosen.state, "not-repository");
    return { repository: status.repository, files: status.files.map((file) => file.relativePath) };
  });

  const pair = join(base, "pair");
  const first = join(pair, "alpha");
  const second = join(pair, "beta");
  await makeRepository(first, "a.txt", "a\n");
  await makeRepository(second, "b.txt", "b\n");

  await check("a project with two repositories lists both and follows the chosen one", async () => {
    folders = [pair];
    const automatic = await explorer.git.status({ scope: SCOPE, root: pair, ignored: false });
    assert.equal(automatic.state, "ready");
    assert.deepEqual(automatic.repositories, [first, second]);
    assert.equal(automatic.repository, first);
    const chosen = await explorer.git.status({ scope: SCOPE, root: pair, ignored: false, repository: second });
    assert.equal(chosen.repository, second);
    const log = await explorer.git.log({ scope: SCOPE, root: pair, repository: second, skip: 0, limit: 5 });
    assert.equal(log.commits[0]?.subject, "Add b.txt");
    const stale = await explorer.git.status({
      scope: SCOPE,
      root: pair,
      ignored: false,
      repository: join(pair, "gone"),
    });
    assert.equal(stale.repository, first);
    return { repositories: chosen.repositories, chosen: chosen.repository };
  });

  await check("a repository two folders deep is found when no direct subfolder has one", async () => {
    const deep = join(base, "deep");
    const nested = join(deep, "group", "service");
    await makeRepository(nested, "s.txt", "s\n");
    await mkdir(join(deep, "node_modules", "pkg", ".git"), { recursive: true });
    folders = [deep];
    const status = await explorer.git.status({ scope: SCOPE, root: deep, ignored: false });
    assert.equal(status.state, "ready");
    assert.deepEqual(status.repositories, [nested]);
    return { repository: status.repository };
  });

  await check("a chosen repository outside the project or not at a repository top is refused", async () => {
    folders = [project];
    await assert.rejects(
      explorer.git.log({ scope: SCOPE, root: project, repository: repo, skip: 0, limit: 5 }),
      /not in the folders of the project/u,
    );
    const notTop = await explorer.git.log({
      scope: SCOPE,
      root: project,
      repository: join(project, "notes"),
      skip: 0,
      limit: 5,
    });
    assert.equal(notTop.state, "not-repository");
  });

  await check("a plain project folder still says it is not a repository", async () => {
    folders = [plain];
    const status = await explorer.git.status({ scope: SCOPE, root: plain, ignored: false });
    assert.equal(status.state, "not-repository");
    assert.equal(status.repositories, undefined);
    folders = [repo];
  });

  const graphRepo = join(base, "graph");
  const graphSub = join(graphRepo, "sub");
  await mkdir(graphSub, { recursive: true });
  gitIn(graphRepo, "init", "-q", "-b", "main");
  const step = async (file: string, text: string, seconds: number, message: string) => {
    await writeFile(join(graphRepo, file), text);
    gitIn(graphRepo, "add", "-A");
    commitAt(graphRepo, seconds, "-m", message);
  };
  await step("a.txt", "a\n", 1, "A");
  await step("sub/s.txt", "s1\n", 2, "B");
  gitIn(graphRepo, "checkout", "-q", "-b", "feature");
  await step("sub/f.txt", "f1\n", 3, "F1");
  gitIn(graphRepo, "checkout", "-q", "main");
  await step("sub/s.txt", "s2\n", 4, "C");
  gitIn(graphRepo, "checkout", "-q", "feature");
  await step("f.txt", "f2\n", 5, "F2");
  gitIn(graphRepo, "checkout", "-q", "main");
  execFileSync(
    "git",
    ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "merge", "-q", "--no-ff", "-m", "M", "feature"],
    {
      cwd: graphRepo,
      windowsHide: true,
      env: { ...process.env, GIT_AUTHOR_DATE: "1700000360 +0000", GIT_COMMITTER_DATE: "1700000360 +0000" },
    },
  );
  gitIn(graphRepo, "checkout", "-q", "-b", "side");
  await step("side.txt", "side\n", 7, "S1");
  gitIn(graphRepo, "checkout", "-q", "main");
  await step("sub/s.txt", "s3\n", 8, "D");
  gitIn(graphRepo, "tag", "v2");

  await check("the log of a repository with branches and a merge gives lanes that split and join", async () => {
    folders = [graphRepo];
    const log = await explorer.git.log({ scope: SCOPE, root: graphRepo, skip: 0, limit: 50 });
    assert.ok(isExplorerGitLog(log));
    assert.deepEqual(
      log.commits.map((commit) => commit.subject),
      ["D", "M", "F2", "C", "F1", "B", "A"],
    );
    assert.equal(log.allBranches, false);
    const rows = layoutGitGraph(log.commits);
    const at = (subject: string) => log.commits.findIndex((commit) => commit.subject === subject);
    const merge = rows[at("M")];
    assert.deepEqual(log.commits[at("M")]?.parents, [log.commits[at("C")]?.hash, log.commits[at("F2")]?.hash]);
    assert.deepEqual(
      merge?.lines.filter((line) => line.part === "bottom").map((line) => line.to),
      [0, 1],
    );
    assert.equal(rows[at("F2")]?.lane, 1);
    assert.equal(rows[at("F1")]?.lane, 1);
    assert.deepEqual(
      rows[at("F1")]?.lines.filter((line) => line.part === "bottom").map((line) => [line.from, line.to]),
      [[1, 0]],
    );
    assert.equal(rows[at("B")]?.lane, 0);
    assert.deepEqual(rows[at("A")]?.below, []);
    assert.equal(Math.max(...rows.map((row) => row.width)), 2);
    assert.notEqual(rows[at("F2")]?.color, rows[at("C")]?.color);
    assert.ok(log.commits[0]?.refs.includes("HEAD -> main"));
    assert.ok(log.commits[0]?.refs.includes("tag: v2"));
    return rows.map((row, index) => `${log.commits[index]?.subject}@${row.lane}`);
  });

  await check("all branches adds the commits of a branch that is not merged", async () => {
    const log = await explorer.git.log({ scope: SCOPE, root: graphRepo, skip: 0, limit: 50, allBranches: true });
    assert.ok(isExplorerGitLog(log));
    assert.equal(log.allBranches, true);
    assert.deepEqual(
      log.commits.map((commit) => commit.subject),
      ["D", "S1", "M", "F2", "C", "F1", "B", "A"],
    );
    assert.ok(log.commits[1]?.refs.includes("side"));
    const rows = layoutGitGraph(log.commits);
    assert.equal(rows[1]?.lane, 1);
    assert.deepEqual(rows.at(-1)?.below, []);
    return rows.map((row, index) => `${log.commits[index]?.subject}@${row.lane}`);
  });

  await check("pages of the log give the same graph as one long log", async () => {
    const whole = await explorer.git.log({ scope: SCOPE, root: graphRepo, skip: 0, limit: 50, allBranches: true });
    const pages = [];
    for (let skip = 0; ; skip += 3) {
      const page = await explorer.git.log({ scope: SCOPE, root: graphRepo, skip, limit: 3, allBranches: true });
      pages.push(page);
      if (!page.more) break;
    }
    assert.equal(pages.length, 3);
    assert.ok(pages.slice(0, -1).every((page) => page.more && page.commits.length === 3));
    const joined = pages.flatMap((page) => page.commits);
    assert.deepEqual(
      joined.map((commit) => commit.hash),
      whole.commits.map((commit) => commit.hash),
    );
    assert.deepEqual(layoutGitGraph(joined), layoutGitGraph(whole.commits));
    const firstPage = layoutGitGraph(pages[0]?.commits ?? []);
    assert.deepEqual(firstPage, layoutGitGraph(whole.commits).slice(0, 3));
    return { pages: pages.map((page) => page.commits.length) };
  });

  await check("the log of a subfolder links each commit to a parent in the same list", async () => {
    folders = [graphSub];
    const log = await explorer.git.log({ scope: SCOPE, root: graphSub, skip: 0, limit: 50, allBranches: true });
    assert.equal(log.state, "ready");
    const shown = new Set(log.commits.map((commit) => commit.hash));
    for (const commit of log.commits)
      for (const parent of commit.parents) assert.ok(shown.has(parent), `${commit.subject} has a hidden parent.`);
    assert.deepEqual(layoutGitGraph(log.commits).at(-1)?.below, []);
    folders = [repo];
    return log.commits.map((commit) => commit.subject);
  });

  if (process.platform === "win32") {
    report.skipped.push("slow git wrapper: needs a POSIX shell");
  } else {
    const tools = join(base, "tools");
    await mkdir(tools);
    const slowGit = join(tools, "slow-git");
    const argsLog = join(tools, "args.txt");
    await writeFile(slowGit, `#!/bin/sh\nprintf '%s\\n' "$@" > "${argsLog}"\nexec sleep 30\n`);
    await chmod(slowGit, 0o755);
    const cloud = join(base, "Library", "CloudStorage", "Drive", "project");
    await makeRepository(cloud, "c.txt", "c\n");
    const slowRoots = [cloud, repo];
    const slow = createExplorerGit({
      roots: async () => resolveRoots(slowRoots),
      command: slowGit,
      timeoutMs: 1_500,
    });

    await check("a hanging git is stopped at the time limit and the event loop stays free", async () => {
      const started = performance.now();
      const { value, gapMs } = await eventLoopGap(() =>
        slow.status({ scope: SCOPE, root: repo, ignored: false }).then(
          () => null,
          (error: unknown) => error,
        ),
      );
      const elapsedMs = performance.now() - started;
      assert.ok(value instanceof Error, "The status did not fail.");
      assert.match(value.message, /took too long/u);
      assert.ok(elapsedMs < 4_000, `The status took ${Math.round(elapsedMs)} ms.`);
      assert.ok(gapMs < 500, `The event loop stopped for ${Math.round(gapMs)} ms.`);
      return { elapsedMs: Math.round(elapsedMs), eventLoopGapMs: Math.round(gapMs) };
    });

    await check("a time-out in a cloud folder explains cloud-only files", async () => {
      const error = await slow.status({ scope: SCOPE, root: cloud, ignored: false }).then(
        () => null,
        (failure: unknown) => failure,
      );
      assert.ok(error instanceof Error, "The status did not fail.");
      assert.match(error.message, /cloud folder/u);
      return { message: error.message };
    });

    const realGit = execFileSync("sh", ["-c", "command -v git"], { encoding: "utf8" }).trim();
    const slowBranches = join(tools, "slow-branches-git");
    await writeFile(
      slowBranches,
      `#!/bin/sh\nfor arg in "$@"; do\n  if [ "$arg" = "--branches" ]; then exec sleep 30; fi\ndone\nexec "${realGit}" "$@"\n`,
    );
    await chmod(slowBranches, 0o755);
    const branchRoots = [graphRepo];
    const slowList = createExplorerGit({ roots: async () => resolveRoots(branchRoots), command: slowBranches });

    await check("a slow branch list falls back to the current branch within the refs time limit", async () => {
      const started = performance.now();
      const { value, gapMs } = await eventLoopGap(() =>
        slowList.log({ scope: SCOPE, root: graphRepo, skip: 0, limit: 50, allBranches: true }),
      );
      const elapsedMs = performance.now() - started;
      assert.equal(value.state, "ready");
      assert.equal(value.allBranches, false);
      assert.deepEqual(
        value.commits.map((commit) => commit.subject),
        ["D", "M", "F2", "C", "F1", "B", "A"],
      );
      assert.ok(elapsedMs < 7_000, `The log took ${Math.round(elapsedMs)} ms.`);
      assert.ok(gapMs < 500, `The event loop stopped for ${Math.round(gapMs)} ms.`);
      const againStarted = performance.now();
      const again = await slowList.log({ scope: SCOPE, root: graphRepo, skip: 0, limit: 50, allBranches: true });
      const againMs = performance.now() - againStarted;
      assert.equal(again.allBranches, false);
      assert.ok(againMs < 2_000, `The second log waited ${Math.round(againMs)} ms for the slow branch list again.`);
      return { elapsedMs: Math.round(elapsedMs), eventLoopGapMs: Math.round(gapMs), againMs: Math.round(againMs) };
    });

    await check("git runs with optional locks off and cloud-safe stat settings", async () => {
      const args = (await readFile(argsLog, "utf8")).split("\n");
      for (const expected of ["--no-optional-locks", "core.trustctime=false", "core.checkStat=minimal"])
        assert.ok(args.includes(expected), `${expected} is missing.`);
      return { args: args.filter(Boolean).slice(0, 12) };
    });
  }

  explorer.close();
  report.passed = report.checks.every((item) => item.passed);
} finally {
  await rm(base, { recursive: true, force: true }).catch(() => undefined);
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  process.stdout.write(`Report: ${join(OUT, "report.json")}\n`);
}

process.exit(report.passed ? 0 : 1);
