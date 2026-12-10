// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the tests read JSON replies of the Rust helpers.
// QA (QA-WT): JSON-lines framing of the other Rust helpers (QA bug #12, the class of #4). serde_json writes U+2028 and
// U+2029 raw inside strings (valid JSON), and node:readline also ends a line at them, so a reply that holds one is cut
// in two halves that do not parse, and the call never settles (main-thread readers) or blocks the calling thread
// until its time-out (the synchronous catalog, 60 s in the app). Each case runs the real helper.
import { ChildProcess, type SpawnOptions, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { PassThrough } from "node:stream";
import { Effect } from "effect";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { startAcpAuthentication } from "../../backend/acp-sign-in";
import type { AgentDatabaseHostMessage } from "../../backend/agent-data/agent-database-protocol";
import { formatLocalServerCommand, formatLocalServerReady, type LocalServerCommand } from "../local-server-child";
import { LOCAL_SERVERS_FILE } from "../local-servers/local-server-registry";
import { LocalServers } from "../local-servers/local-servers";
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

type Reader = (stream: NodeJS.ReadableStream, onLine: (line: string) => void) => () => void;
const workerReader = new Function(`${JSON_LINES_WORKER_SOURCE}\nreturn onJsonLines;`)() as Reader;

describe.each([
  ["onJsonLines", onJsonLines as Reader],
  ["JSON_LINES_WORKER_SOURCE", workerReader],
])("QA line framing: %s", (_name, reader) => {
  const lines = async (chunks: (string | Buffer)[], end = true) => {
    const stream = new PassThrough();
    const seen: string[] = [];
    reader(stream, (line) => seen.push(line));
    for (const chunk of chunks) stream.write(chunk);
    if (end) stream.end();
    await new Promise((done) => setImmediate(done));
    return seen;
  };

  it("ends lines at a newline only, also across chunks and inside a UTF-8 sequence", async () => {
    const text = Buffer.from('{"a":"x\u2028y\u2029z"}\r\n{"b":1}\n', "utf8");
    const cut = text.indexOf(0xe2) + 1; // in the middle of U+2028
    expect(await lines([text.subarray(0, cut), text.subarray(cut)])).toEqual(['{"a":"x\u2028y\u2029z"}', '{"b":1}']);
  });

  it("passes on a line once its newline came, and the rest when the stream ends (as readline does)", async () => {
    expect(await lines(['{"a":', '1}\n{"b"'], false)).toEqual(['{"a":1}']);
    expect(await lines(['{"a":', '1}\n{"b"'])).toEqual(['{"a":1}', '{"b"']);
    expect(await lines(['{"a":1}\n'])).toEqual(['{"a":1}']);
  });

  it("stops reading when told to", async () => {
    const stream = new PassThrough();
    const seen: string[] = [];
    const stop = reader(stream, (line) => seen.push(line));
    stream.write("one\n");
    await new Promise((done) => setImmediate(done));
    stop();
    stream.write("two\n");
    await new Promise((done) => setImmediate(done));
    expect(seen).toEqual(["one"]);
  });

  it("reads a stream that gives strings (setEncoding) the same way", async () => {
    const stream = new PassThrough();
    stream.setEncoding("utf8");
    const seen: string[] = [];
    reader(stream, (line) => seen.push(line));
    stream.write(Buffer.from('{"a":"x y"}\n{"b":10}\n{"c"', "utf8"));
    stream.end();
    await new Promise((done) => setImmediate(done));
    expect(seen).toEqual(['{"a":"x y"}', '{"b":10}', '{"c"']);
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

// A fake ACP agent: answers `initialize` with one sign-in method whose name holds the character of argv[2] (written raw,
// as JSON.stringify and serde_json do), and `authenticate` with success.
const ACP_AGENT = `const name = "Sign in" + String.fromCharCode(Number(process.argv[2])) + "with the test";
let buffer = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buffer += chunk;
  for (let at = buffer.indexOf("\\n"); at !== -1; at = buffer.indexOf("\\n")) {
    const message = JSON.parse(buffer.slice(0, at));
    buffer = buffer.slice(at + 1);
    const result =
      message.method === "initialize"
        ? { protocolVersion: 1, authMethods: [{ id: "qa-method", name, description: null }], agentCapabilities: {} }
        : message.method === "authenticate" ? {} : undefined;
    if (result) process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: message.id, result }) + "\\n");
  }
});
`;

describe("QA line framing: ACP sign-in (src/backend/acp-sign-in.ts)", () => {
  let agent = "";
  beforeAll(() => {
    agent = join(mkdtempSync(join(tmpdir(), "qa-line-framing-acp-")), "agent.cjs");
    writeFileSync(agent, ACP_AGENT);
  });
  afterAll(() => rmSync(join(agent, ".."), { recursive: true, force: true }));

  const signIn = (code: number) =>
    Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const { done } = yield* startAcpAuthentication({
            executable: process.execPath,
            argv: [agent, String(code)],
            env: {},
            methodId: "qa-method",
            timeoutMs: 5000,
          });
          yield* done;
        }),
      ),
    );

  it("signs in when the method name holds a space (control)", async () => {
    await expect(signIn(0x20)).resolves.toBeUndefined();
  }, 20_000);

  // Before: the `initialize` answer was cut in two, neither half parsed, and the sign-in failed after its time-out
  // ("did not start") although the agent had answered at once.
  it.each(SEPARATOR_CASES)(
    "signs in when the method name holds %s",
    async (_name, separator) => {
      await expect(signIn(separator.charCodeAt(0))).resolves.toBeUndefined();
    },
    20_000,
  );

  it("node:readline (the reader before) cuts that answer into halves that do not parse", async () => {
    const child = spawn(process.execPath, [agent, String(0x2028)], { stdio: ["pipe", "pipe", "ignore"] });
    try {
      const lines: string[] = [];
      createInterface({ input: child.stdout }).on("line", (line) => lines.push(line));
      child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params: {} })}\n`);
      await within(
        new Promise<void>((done) => {
          const poll = setInterval(() => {
            if (lines.length >= 2) {
              clearInterval(poll);
              done();
            }
          }, 10);
        }),
        5000,
      );
      expect(lines).toHaveLength(2);
      for (const line of lines) expect(() => JSON.parse(line)).toThrow();
    } finally {
      child.kill();
    }
  }, 20_000);
});

// A server on this computer is the app itself as a child: it writes its ready line (with the server name the user
// typed, JSON.stringify keeps U+2028 raw) and reads commands, both as lines. src/main/local-servers/local-servers.ts read
// the ready line with node:readline: a name that holds U+2028 or U+2029 cut it, and the server never started (the
// 90 s wait ran out).
class ReadyChild extends ChildProcess {
  readonly #stdout = new PassThrough();
  readonly #stdin = new PassThrough();
  override readonly stdio: ChildProcess["stdio"] = [
    this.#stdin,
    this.#stdout,
    new PassThrough(),
    new PassThrough(),
    undefined,
  ];
  constructor(name: string) {
    super();
    this.stdin = this.#stdin;
    this.stdout = this.#stdout;
    this.stderr = new PassThrough();
    this.#stdin.resume();
    const ready = {
      serverId: "server-on-this-computer",
      serverName: name,
      apiUrl: "http://127.0.0.1:45123",
      fingerprint: "fingerprint-1",
      publicKey: "public-key-1",
      ownerMemberId: "owner-member-1",
    };
    setImmediate(() => this.#stdout.write(formatLocalServerReady(ready)));
  }
  override kill(signal?: NodeJS.Signals | number): boolean {
    setImmediate(() => this.emit("exit", null, typeof signal === "string" ? signal : null));
    return true;
  }
}

describe("QA line framing: a server on this computer (src/main/local-servers/local-servers.ts)", () => {
  let root = "";
  beforeAll(() => {
    root = mkdtempSync(join(tmpdir(), "qa-line-framing-local-"));
  });
  afterAll(() => rmSync(root, { recursive: true, force: true }));

  const start = async (name: string) => {
    const folder = mkdtempSync(join(root, "run-"));
    const local = new LocalServers({
      registryPath: join(folder, LOCAL_SERVERS_FILE),
      userDataRoot: join(folder, "local-servers"),
      agentRoot: join(folder, "CodeBot", "Servers"),
      runtimeRoot: join(folder, "provider-runtimes"),
      cipher: {
        encrypt: (value) => Buffer.from(`sealed:${value}`).reverse(),
        decrypt: (value) => Buffer.from(value).reverse().toString().slice("sealed:".length),
      },
      remoteServers: {
        setThisComputerServers: () => undefined,
        setRegisteredThisComputerServers: () => undefined,
        attachLocalServer: (input) =>
          Effect.succeed({
            notificationsMuted: false,
            notificationsMutedUntil: null,
            notificationLevel: "all",
            id: input.serverId,
            kind: "remote",
            apiUrl: "http://127.0.0.1:45123",
            remoteDesktopAvailable: false,
            logoUrl: null,
            name,
            role: "owner",
            state: "online",
            active: false,
            thisComputer: true,
          }),
        detachLocalServer: () => Effect.void,
      },
      account: {
        accountId: () => "account-1",
        register: () => Effect.void,
        credential: () => "machine-token",
        listMembers: () => Effect.succeed([]),
        remove: () => Effect.void,
        apiOrigin: "https://api.codebot.example",
        requestAuthorized: () => Effect.succeed(null),
        downloadAuthorized: () => Effect.succeed(new Uint8Array()),
      },
      command: { executable: "/Applications/CodeBot.app/Contents/MacOS/CodeBot", args: [] },
      trash: () => Promise.resolve(),
      log: { info: () => undefined, warn: () => undefined },
      platform: "darwin",
      spawn: (_command: string, _args: readonly string[], _options: SpawnOptions) => new ReadyChild(name),
    });
    await Effect.runPromise(local.load());
    await Effect.runPromise(local.initialize());
    try {
      const summary = await within(Effect.runPromise(local.create(name)), 10_000);
      return { summary, list: local.list().servers };
    } finally {
      await Effect.runPromise(local.stop());
    }
  };

  it("starts a server named without line separators (control)", async () => {
    const { list } = await start("Design studio");
    expect(list.map((server) => server.name)).toEqual(["Design studio"]);
  }, 20_000);

  it.each(SEPARATOR_CASES)(
    "starts a server whose name holds %s",
    async (_name, separator) => {
      const { list } = await start(`Design${separator}studio`);
      expect(list.map((server) => server.name)).toEqual([`Design${separator}studio`]);
    },
    20_000,
  );
});

// The other way: the app writes commands to the child's control pipe (formatLocalServerCommand; JSON.stringify keeps
// U+2028 raw): the account's members (names people typed) and marketplace answers (listing text from the account API).
// The child (readCommands in src/main/application-services.ts) read them with node:readline: a command that held U+2028
// or U+2029 was cut, neither half parsed (the child drops a line it cannot parse), so a members update was lost and a
// marketplace read waited out its 60 s and failed. The child now reads them with onJsonLines.
describe("QA line framing: commands to a server on this computer (readCommands, application-services.ts)", () => {
  const commands = (separator: string): LocalServerCommand[] => [
    { type: "members", members: [{ username: "ana", displayName: `Ana${separator}Lima` }] },
    { type: "marketplace", id: "request-1", value: { name: `Notes${separator}helper` } },
  ];
  const read = async (reader: Reader, text: string) => {
    const stream = new PassThrough();
    const seen: string[] = [];
    reader(stream, (line) => seen.push(line));
    stream.end(Buffer.from(text, "utf8"));
    await new Promise((done) => setImmediate(done));
    return seen;
  };
  const readline: Reader = (stream, onLine) => {
    const lines = createInterface({ input: stream });
    lines.on("line", onLine);
    return () => lines.close();
  };

  it.each(SEPARATOR_CASES)(
    "node:readline (the reader before) cuts a command that holds %s",
    async (_name, separator) => {
      for (const command of commands(separator)) {
        const lines = await read(readline, formatLocalServerCommand(command));
        expect(lines).toHaveLength(2);
        for (const line of lines) expect(() => JSON.parse(line)).toThrow();
      }
    },
  );

  it.each(SEPARATOR_CASES)(
    "onJsonLines (the reader now) gives a command that holds %s whole",
    async (_name, separator) => {
      const sent = commands(separator);
      const lines = await read(onJsonLines, sent.map(formatLocalServerCommand).join(""));
      expect(lines.map((line) => JSON.parse(line))).toEqual(sent);
    },
  );
});
