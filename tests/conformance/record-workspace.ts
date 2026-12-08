// Records the workspace (explorer) fixtures from the real TypeScript handlers.
//   bun tests/conformance/record-workspace.ts
// Each case builds a small folder tree (the `setup` field), runs the TS explorer code, and stores the
// result with the folder replaced by `${ROOT}`. The Rust runner (crates/workspace/tests/conformance.rs)
// rebuilds the same tree, replaces `${ROOT}`, adds `folders: [root]` to the params and compares.
// `setup` is an extra field: the other runners ignore it.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createExplorerFiles } from "../../src/main/explorer/explorer-files";
import { createExplorerGit } from "../../src/main/explorer/explorer-git";
import { resolveRoots } from "../../src/main/explorer/explorer-paths";

const MTIME_MS = 1_760_000_000_000;
const here = dirname(fileURLToPath(import.meta.url));
const outDir = join(here, "fixtures");
const scope = { agentId: "agent-1" };

interface Setup {
  /** relative path -> text, or { base64 } for bytes. A path that ends with "/" is a folder. */
  files: Record<string, string | { base64: string }>;
}

interface Case {
  name: string;
  method: string;
  /** Payload, with ${ROOT} where the folder goes. */
  payload: unknown;
  setup: Setup;
}

const text = (value: string) => value;
const bytes = (...values: number[]) => ({ base64: Buffer.from(values).toString("base64") });
const b64 = (buffer: Buffer) => ({ base64: buffer.toString("base64") });

const common: Setup = {
  files: {
    "docs/": "",
    "docs/readme.md": "# Title\n",
    "src/": "",
    "src/a.ts": "export const a = 1;\n",
    "file10.txt": "ten",
    "File2.txt": "two",
    "file1.txt": "one",
    "_under.txt": "u",
    "Zeta/": "",
    "alpha/": "",
    "data.json": '{"a":1}\n',
    "crlf.txt": "one\r\ntwo\r\nthree\r\n",
    "mixed.txt": "one\r\ntwo\nthree\n",
    "bom.txt": b64(Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from("hi\n")])),
    "latin1.txt": b64(Buffer.from([0x63, 0x61, 0x66, 0xe9, 0x0a])),
    "utf16.txt": b64(Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from("hé\n", "utf16le")])),
    "binary.dat": bytes(0, 1, 2, 3, 4, 5),
    "empty.txt": "",
    "unicode-é.txt": "café\n",
  },
};

const readCase = (name: string, path: string): Case => ({ name: `explorer-read-${name}`, method: "explorer:read", payload: { scope, path: `\${ROOT}/${path}` }, setup: common });

const cases: Case[] = [
  { name: "explorer-roots-tree", method: "explorer:roots", payload: { agentId: "agent-tree" }, setup: common },
  { name: "explorer-list-root", method: "explorer:list", payload: { scope, path: "${ROOT}" }, setup: common },
  { name: "explorer-list-offset", method: "explorer:list", payload: { scope, path: "${ROOT}", offset: 20 }, setup: common },
  { name: "explorer-list-subfolder", method: "explorer:list", payload: { scope, path: "${ROOT}/docs" }, setup: common },
  { name: "explorer-list-outside", method: "explorer:list", payload: { scope, path: "/definitely-not-inside" }, setup: common },
  { name: "explorer-list-relative", method: "explorer:list", payload: { scope, path: "docs" }, setup: common },
  { name: "explorer-list-missing", method: "explorer:list", payload: { scope, path: "${ROOT}/nope" }, setup: common },
  { name: "explorer-list-dotdot", method: "explorer:list", payload: { scope, path: "${ROOT}/docs/../src" }, setup: common },
  { name: "explorer-list-on-file", method: "explorer:list", payload: { scope, path: "${ROOT}/data.json" }, setup: common },
  { name: "explorer-stat-file", method: "explorer:stat", payload: { scope, path: "${ROOT}/data.json" }, setup: common },
  { name: "explorer-stat-folder", method: "explorer:stat", payload: { scope, path: "${ROOT}/docs" }, setup: common },
  { name: "explorer-stat-missing", method: "explorer:stat", payload: { scope, path: "${ROOT}/nope.txt" }, setup: common },
  readCase("text", "src/a.ts"),
  readCase("markdown", "docs/readme.md"),
  readCase("json", "data.json"),
  readCase("crlf", "crlf.txt"),
  readCase("mixed-endings", "mixed.txt"),
  readCase("utf8-bom", "bom.txt"),
  readCase("latin1", "latin1.txt"),
  readCase("utf16le-bom", "utf16.txt"),
  readCase("binary", "binary.dat"),
  readCase("empty", "empty.txt"),
  readCase("unicode-name", "unicode-é.txt"),
  readCase("folder", "docs"),
  readCase("missing", "nope.txt"),
  {
    name: "explorer-write-conflict-changed",
    method: "explorer:write",
    payload: { scope, path: "${ROOT}/data.json", content: "x", encoding: "utf8", bom: false, lineEnding: "lf", expected: { modifiedAt: 1, size: 1 } },
    setup: common,
  },
  {
    name: "explorer-write-conflict-gone",
    method: "explorer:write",
    payload: { scope, path: "${ROOT}/new.txt", content: "x", encoding: "utf8", bom: false, lineEnding: "lf", expected: { modifiedAt: 1, size: 1 } },
    setup: common,
  },
  {
    name: "explorer-write-folder",
    method: "explorer:write",
    payload: { scope, path: "${ROOT}/docs", content: "x", encoding: "utf8", bom: false, lineEnding: "lf", expected: null },
    setup: common,
  },
  {
    name: "explorer-write-outside",
    method: "explorer:write",
    payload: { scope, path: "/tmp-not-inside/x.txt", content: "x", encoding: "utf8", bom: false, lineEnding: "lf", expected: null },
    setup: common,
  },
  { name: "explorer-create-exists", method: "explorer:create", payload: { scope, parent: "${ROOT}", name: "docs", kind: "directory" }, setup: common },
  { name: "explorer-create-bad-name", method: "explorer:create", payload: { scope, parent: "${ROOT}", name: "a/b", kind: "file" }, setup: common },
  { name: "explorer-create-parent-file", method: "explorer:create", payload: { scope, parent: "${ROOT}/data.json", name: "x", kind: "file" }, setup: common },
  { name: "explorer-rename-root", method: "explorer:rename", payload: { scope, path: "${ROOT}", name: "other" }, setup: common },
  { name: "explorer-rename-exists", method: "explorer:rename", payload: { scope, path: "${ROOT}/data.json", name: "crlf.txt" }, setup: common },
  { name: "explorer-rename-missing", method: "explorer:rename", payload: { scope, path: "${ROOT}/nope.txt", name: "x.txt" }, setup: common },
  { name: "explorer-trash-root", method: "explorer:trash", payload: { scope, path: "${ROOT}" }, setup: common },
  { name: "explorer-git-status-not-repo", method: "explorer:git-status", payload: { scope, root: "${ROOT}", ignored: false }, setup: common },
  { name: "explorer-git-log-not-repo", method: "explorer:git-log", payload: { scope, root: "${ROOT}", skip: 0, limit: 50 }, setup: common },
  { name: "explorer-git-commit-files-not-repo", method: "explorer:git-commit-files", payload: { scope, root: "${ROOT}", hash: "abc123" }, setup: common },
  { name: "explorer-git-diff-not-repo", method: "explorer:git-diff", payload: { scope, root: "${ROOT}", path: "${ROOT}/data.json", hash: null, originalPath: null }, setup: common },
  { name: "explorer-git-status-outside-root", method: "explorer:git-status", payload: { scope, root: "${ROOT}/docs", ignored: false }, setup: common },
];

function build(setup: Setup): string {
  const parent = realpathSync(mkdtempSync(join(tmpdir(), "ws-fixture-")));
  const root = join(parent, "project");
  mkdirSync(root);
  const dirs: string[] = [];
  for (const [path, content] of Object.entries(setup.files)) {
    const full = join(root, path);
    if (path.endsWith("/")) {
      mkdirSync(full, { recursive: true });
      dirs.push(full);
      continue;
    }
    mkdirSync(dirname(full), { recursive: true });
    writeFileSync(full, typeof content === "string" ? content : Buffer.from(content.base64, "base64"));
    utimesSync(full, MTIME_MS / 1000, MTIME_MS / 1000);
  }
  for (const dir of dirs) utimesSync(dir, MTIME_MS / 1000, MTIME_MS / 1000);
  return root;
}

function substitute<T>(value: T, from: string, to: string): T {
  return JSON.parse(JSON.stringify(value).split(from).join(to)) as T;
}

async function run(method: string, payload: any, root: string): Promise<unknown> {
  const roots = async () => resolveRoots([root]);
  const files = createExplorerFiles({
    roots,
    trash: async () => undefined,
    reveal: () => undefined,
    fileUrl: (s, f) => `codebot-attachment://explorer/agent/${encodeURIComponent(s.agentId)}/${encodeURIComponent(f.name)}`,
  });
  const git = createExplorerGit({ roots });
  switch (method) {
    case "explorer:roots": return files.roots(payload);
    case "explorer:list": return files.list(payload);
    case "explorer:stat": return files.stat(payload);
    case "explorer:read": return files.read(payload);
    case "explorer:write": return files.write(payload);
    case "explorer:create": return files.create(payload);
    case "explorer:rename": return files.rename(payload);
    case "explorer:trash": return files.trash(payload);
    case "explorer:git-status": return git.status(payload);
    case "explorer:git-log": return git.log(payload);
    case "explorer:git-commit-files": return git.commitFiles(payload);
    case "explorer:git-diff": return git.diff(payload);
    default: throw new Error(`No recorder for ${method}.`);
  }
}

mkdirSync(outDir, { recursive: true });
let index = 0;
for (const testCase of cases) {
  index += 1;
  const root = build(testCase.setup);
  try {
    const payload = substitute(testCase.payload, "${ROOT}", root.replaceAll("\\", "\\\\"));
    let outcome: unknown;
    try {
      const result = await run(testCase.method, payload, root);
      outcome = { result: substitute(result ?? null, root.replaceAll("\\", "\\\\"), "${ROOT}") };
    } catch (error) {
      outcome = { error: { code: -32603, message: error instanceof Error ? error.message.split(root).join("${ROOT}") : String(error) } };
    }
    const fixture = {
      format: 1,
      name: testCase.name,
      source: "recorded",
      method: testCase.method,
      params: { serverId: "local", payload: testCase.payload },
      events: [],
      outcome,
      setup: testCase.setup,
    };
    writeFileSync(join(outDir, `ws-${String(index).padStart(3, "0")}-${testCase.name}.json`), `${JSON.stringify(fixture, null, 2)}\n`);
  } finally {
    rmSync(dirname(root), { recursive: true, force: true });
  }
}
console.log(`Wrote ${index} workspace fixtures to ${outDir}`);
