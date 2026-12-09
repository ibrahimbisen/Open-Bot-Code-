import { constants } from "node:fs";
import { copyFile, lstat, mkdir, readdir, readFile, stat } from "node:fs/promises";
import { join } from "node:path";
import { DEFAULT_PROJECT_SCAFFOLD, PROJECT_FILE_MAP_PATH, type ProjectScaffoldSetting } from "@codebot/contracts/ipc";
import { createCodeBotLogger, toLogValue } from "@codebot/logging";
import { Effect } from "effect";
import { isMissingFileError } from "../file-errors";
import { agentProjectContext } from "./project-context";
import { refreshFileMap } from "./project-file-map";

const logger = createCodeBotLogger("project-scaffold");

const TEMPLATE_INSTRUCTIONS_FILE = "CLAUDE.md";
const TEMPLATE_FOLDER = ".claude";
const TEMPLATE_FILE_LIMIT = 5_000;

export type ScaffoldTarget = "project" | "agent-folder";

interface ScaffoldSource {
  settings: () => ProjectScaffoldSetting;
  bundledTemplate: string | null;
}

let source: ScaffoldSource = { settings: () => DEFAULT_PROJECT_SCAFFOLD, bundledTemplate: null };

export function setProjectScaffoldSource(next: ScaffoldSource): void {
  source = next;
}

export function projectScaffoldSettings(): ProjectScaffoldSetting {
  return source.settings();
}

const copies = new Map<string, Promise<void>>();

async function entryExists(path: string): Promise<boolean> {
  return lstat(path).then(
    () => true,
    (error: unknown) => {
      if (isMissingFileError(error)) return false;
      throw error;
    },
  );
}

async function isFolder(path: string): Promise<boolean> {
  return (await stat(path).catch(() => null))?.isDirectory() === true;
}

async function copyTree(from: string, to: string, copied: { files: number }): Promise<void> {
  await mkdir(to, { recursive: true });
  for (const entry of await readdir(from, { withFileTypes: true })) {
    if (copied.files >= TEMPLATE_FILE_LIMIT) return;
    const source = join(from, entry.name);
    const target = join(to, entry.name);
    if (entry.isDirectory()) await copyTree(source, target, copied);
    else if (entry.isFile()) {
      await copyFile(source, target, constants.COPYFILE_EXCL);
      copied.files += 1;
    }
  }
}

async function copyTemplate(folder: string, target: ScaffoldTarget): Promise<void> {
  const settings = source.settings();
  if (!settings.templateCopy) return;
  const template = settings.templateFolder || source.bundledTemplate;
  if (!template || !(await isFolder(template))) {
    logger.info("Skipped the project template: the template folder is missing.", { template: template ?? null });
    return;
  }
  if (!(await isFolder(folder))) return;
  if (
    (await entryExists(join(folder, TEMPLATE_INSTRUCTIONS_FILE))) ||
    (await entryExists(join(folder, TEMPLATE_FOLDER)))
  )
    return;
  const copied = { files: 0 };
  const entries: string[] = [];
  if (target === "project" && (await stat(join(template, TEMPLATE_INSTRUCTIONS_FILE)).catch(() => null))?.isFile()) {
    await copyFile(
      join(template, TEMPLATE_INSTRUCTIONS_FILE),
      join(folder, TEMPLATE_INSTRUCTIONS_FILE),
      constants.COPYFILE_EXCL,
    );
    copied.files += 1;
    entries.push(TEMPLATE_INSTRUCTIONS_FILE);
  }
  if (await isFolder(join(template, TEMPLATE_FOLDER))) {
    await copyTree(join(template, TEMPLATE_FOLDER), join(folder, TEMPLATE_FOLDER), copied);
    entries.push(`${TEMPLATE_FOLDER}/`);
  }
  logger.info("Copied the project template.", {
    folder,
    template: settings.templateFolder ? "custom" : "bundled",
    entries,
    files: copied.files,
    capped: copied.files >= TEMPLATE_FILE_LIMIT,
  });
}

export const copyProjectTemplate = Effect.fn("ProjectScaffold.copyTemplate")(function* (
  folder: string,
  target: ScaffoldTarget,
) {
  let running = copies.get(folder);
  if (!running) {
    running = copyTemplate(folder, target).finally(() => copies.delete(folder));
    copies.set(folder, running);
  }
  const pending = running;
  yield* Effect.tryPromise(() => pending).pipe(
    Effect.catch((error) =>
      Effect.sync(() =>
        logger.warn("Could not copy the project template.", { folder, error: toLogValue(error.cause) }),
      ),
    ),
  );
});

const CODE_PROJECT_MARKERS = [
  ".git",
  "package.json",
  "Cargo.toml",
  "go.mod",
  "pyproject.toml",
  "requirements.txt",
  "Gemfile",
  "pom.xml",
  "build.gradle",
  "build.gradle.kts",
  "composer.json",
  "CMakeLists.txt",
  "Makefile",
  "deno.json",
  "Package.swift",
  "mix.exs",
];

async function isCodeProject(folder: string): Promise<boolean> {
  for (const marker of CODE_PROJECT_MARKERS)
    if (await entryExists(join(folder, marker)).catch(() => false)) return true;
  return false;
}

export const prepareFileMap = Effect.fn("ProjectScaffold.prepareFileMap")(function* (
  folder: string,
  target: ScaffoldTarget,
) {
  if (!source.settings().fileMap) return false;
  const eligible = yield* Effect.promise(async () => target === "project" || (await isCodeProject(folder)));
  if (!eligible) return false;
  return yield* refreshFileMap(folder);
});

export const fileMapMentioned = Effect.fn("ProjectScaffold.fileMapMentioned")(function* (folder: string) {
  const text = yield* Effect.tryPromise(() => readFile(join(folder, TEMPLATE_INSTRUCTIONS_FILE), "utf8")).pipe(
    Effect.orElseSucceed(() => ""),
  );
  return text.includes("file-map.md");
});

export function agentScaffoldFolder(agent: { id: string; workspacePath: string }): {
  folder: string;
  target: ScaffoldTarget;
} {
  const project = agentProjectContext(agent.id);
  return project
    ? { folder: project.mainFolder, target: "project" }
    : { folder: agent.workspacePath, target: "agent-folder" };
}

export const refreshAgentFileMap = Effect.fn("ProjectScaffold.refreshAgentFileMap")(function* (agent: {
  id: string;
  workspacePath: string;
}) {
  const { folder, target } = agentScaffoldFolder(agent);
  yield* prepareFileMap(folder, target);
});

export function fileMapNote(folder: string): string {
  return `A short file map of this folder is in ${join(folder, PROJECT_FILE_MAP_PATH)}. Read it first to find files. OpenBot Code rewrites it when files change, so do not edit it; it can be up to 10 minutes old.`;
}
