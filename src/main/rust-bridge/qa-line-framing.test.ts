// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the tests read JSON replies of the Rust helpers.
// QA (QA-WT): JSON-lines framing of the other Rust helpers (QA bug #12, the class of #4). serde_json writes U+2028 and
// U+2029 raw inside strings (valid JSON), and node:readline also ends a line at them, so a reply that holds one is cut
// in two halves that do not parse, and the call never settles (main-thread readers) or blocks the calling thread
// until its time-out (the synchronous catalog, 60 s in the app). Each case runs the real helper.
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PassThrough } from "node:stream";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { AgentDatabaseHostMessage } from "../../backend/agent-data/agent-database-protocol";
import { resolveCatalogProbeBinary } from "./catalog";
import { createSyncCatalog } from "./catalog-sync";
import { resolveRustDatabaseHostBinary, spawnRustAgentDatabaseHost } from "./db";
import { JSON_LINES_WORKER_SOURCE, onJsonLines } from "./json-lines";
import { RustOsHost, resolveOsHostBinary } from "./os";
import { RustRemoteHost, resolveRemoteHostBinary } from "./remote";

/** `[name, character]` for U+2028 and U+2029, so the test names show which one. */
const SEPARATOR_CASES = [0x2028, 0x2029].map((code) => [
  `U+${code.toString(16).toUpperCase()}`,
  String.fromCharCode(code),
]);

const within = <T>(promise: Promise<T>, ms: number): Promise<T> =>
  Promise.race([
    promise,
    new Promise<never>((_, reject) => setTimeout(() => reject(new Error(`No reply in ${ms} ms.`)), ms)),
  ]);

type Reader = (stream: NodeJS.ReadableStream, onLine: (line: string) => void) => void;
const workerReader = new Function(`${JSON_LINES_WORKER_SOURCE}\nreturn onJsonLines;`)() as Reader;

describe.each([
  ["onJsonLines", onJsonLines as Reader],
  ["JSON_LINES_WORKER_SOURCE", workerReader],
])("QA line framing: %s", (_name, reader) => {
  const lines = async (chunks: (string | Buffer)[]) => {
    const stream = new PassThrough();
    const seen: string[] = [];
    reader(stream, (line) => seen.push(line));
    for (const chunk of chunks) stream.write(chunk);
    stream.end();
    await new Promise((done) => setImmediate(done));
    return seen;
  };

  it("ends lines at a newline only, also across chunks and inside a UTF-8 sequence", async () => {
    const text = Buffer.from('{"a":"x\u2028y\u2029z"}\r\n{"b":1}\n', "utf8");
    const cut = text.indexOf(0xe2) + 1; // in the middle of U+2028
    expect(await lines([text.subarray(0, cut), text.subarray(cut)])).toEqual(['{"a":"x\u2028y\u2029z"}', '{"b":1}']);
  });

  it("passes on a line only once its newline came", async () => {
    expect(await lines(['{"a":', '1}\n{"b"'])).toEqual(['{"a":1}']);
  });
});

const osBinary = resolveOsHostBinary();
describe.skipIf(!existsSync(osBinary))("QA line framing: RustOsHost (codebot-os-host)", () => {
  let host: RustOsHost | undefined;
  afterAll(() => host?.close());
  const parse = (command: string) => {
    host ??= new RustOsHost(osBinary);
    return within(
      host.call<{ processes: { command: string }[] }>("resource.parsePs", {
        text: `  4242     1  2048   0:01.00 ${command}\n`,
      }),
      5000,
    );
  };

  it("answers a process list without line separators (control)", async () => {
    expect((await parse("/usr/bin/tool --title=a")).processes.map((p) => p.command)).toEqual([
      "/usr/bin/tool --title=a",
    ]);
  });

  // A process whose command line holds U+2028 (any program can start one) made every process list hang for good.
  it.each(SEPARATOR_CASES)("answers a process list whose command holds %s", async (_name, separator) => {
    const command = `/usr/bin/tool --title=a${separator}b`;
    expect((await parse(command)).processes.map((p) => p.command)).toEqual([command]);
  });
});

const remoteBinary = resolveRemoteHostBinary();
describe.skipIf(!existsSync(remoteBinary))("QA line framing: RustRemoteHost (codebot-remote-host)", () => {
  let host: RustRemoteHost | undefined;
  afterAll(() => host?.close());
  const endpoint = (temporaryDirectory: string) => {
    host ??= new RustRemoteHost(remoteBinary);
    return within(
      host.call<{ endpoint: { directory: string } }>("cua.endpoint", {
        platform: "darwin",
        userDataPath: "/Users/someone/Library/Application Support/CodeBot",
        temporaryDirectory,
      }),
      5000,
    );
  };

  it("answers without line separators (control)", async () => {
    expect((await endpoint("/tmp/a")).endpoint.directory).toMatch(/^\/tmp\/a\/codebot-cua-[0-9a-f]{12}$/u);
  });

  it.each(SEPARATOR_CASES)("answers a reply that holds %s", async (_name, separator) => {
    expect((await endpoint(`/tmp/a${separator}b`)).endpoint.directory.startsWith(`/tmp/a${separator}b/`)).toBe(true);
  });
});

const dbBinary = resolveRustDatabaseHostBinary();
describe.skipIf(!existsSync(dbBinary))("QA line framing: Rust agent database host (codebot-db-host)", () => {
  let folder = "";
  beforeAll(() => {
    folder = mkdtempSync(join(tmpdir(), "qa-line-framing-db-"));
  });
  afterAll(() => rmSync(folder, { recursive: true, force: true }));

  // An agent row that holds U+2028 (pasted text) could not be read: the reply was lost and the supervisor killed the
  // host at the statement deadline.
  it("returns rows that hold U+2028 and U+2029", async () => {
    const host = spawnRustAgentDatabaseHost(dbBinary);
    const replies = new Map<number, AgentDatabaseHostMessage>();
    const waiters = new Map<number, () => void>();
    host.onMessage((message) => {
      if (!("id" in message)) return;
      replies.set(message.id, message);
      waiters.get(message.id)?.();
    });
    const limits = {
      maxRows: 500,
      maxResultBytes: 256_000,
      maxCellChars: 2_000,
      maxPageCount: 65_536,
      busyTimeoutMs: 2_000,
    };
    const databasePath = join(folder, "agent.db");
    const run = (id: number, mode: "read" | "write", sql: string, parameters: string[] = []) => {
      const answered = new Promise<AgentDatabaseHostMessage | undefined>((done) =>
        waiters.set(id, () => done(replies.get(id))),
      );
      host.send({
        kind: "statement",
        id,
        databasePath,
        mode,
        provision: id === 1,
        protectedTables: [],
        sql,
        parameters,
        limits,
      });
      return within(answered, 5000);
    };
    try {
      await run(1, "write", "CREATE TABLE notes(text TEXT)");
      await run(2, "write", "INSERT INTO notes VALUES (?), (?), (?)", ["plain", "a\u2028b", "c\u2029d"]);
      expect(await run(3, "read", "SELECT text FROM notes ORDER BY rowid")).toMatchObject({
        id: 3,
        ok: true,
        result: { rows: [["plain"], ["a\u2028b"], ["c\u2029d"]] },
      });
    } finally {
      host.kill();
    }
  });
});

const catalogBinary = resolveCatalogProbeBinary();
describe.skipIf(!existsSync(catalogBinary))("QA line framing: synchronous catalog (catalog-probe)", () => {
  let folder = "";
  beforeAll(() => {
    folder = mkdtempSync(join(tmpdir(), "qa-line-framing-catalog-"));
    for (const name of ["plain", "a\u2028b", "c\u2029d"]) {
      mkdirSync(join(folder, name));
      writeFileSync(join(folder, name, "SKILL.md"), "---\nname: x\ndescription: y\n---\n");
    }
  });
  afterAll(() => rmSync(folder, { recursive: true, force: true }));

  // A skill folder named with U+2028 blocked the main thread for the whole time-out (60 s in the app), then the helper
  // was closed and every later call fell back.
  it("lists skill folders whose names hold U+2028 and U+2029", async () => {
    const sync = createSyncCatalog({ binary: catalogBinary, timeoutMs: 5000 });
    try {
      expect(await sync.ready(20_000)).toBe(true);
      expect(sync.call("catalog:skills.folderNames", { directory: folder })).toEqual(["a\u2028b", "c\u2029d", "plain"]);
      expect(sync.call("catalog:skills.folderNames", { directory: folder })).toHaveLength(3);
    } finally {
      sync.close();
    }
  }, 60_000);
});
