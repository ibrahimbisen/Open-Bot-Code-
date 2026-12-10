// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the fake connections return the JSON shapes the Rust catalog sends.
// biome-ignore-all lint/plugin: the fake connection takes generic JSON in and out, like RustBridgeClient.request.
import { chmodSync, existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { zipSync } from "fflate";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import {
  CATALOG_OUTPUT_EVENT,
  type CatalogRpc,
  catalogApi,
  catalogFallsBack,
  onCatalogFallback,
  opCallKind,
  resolveCatalogProbeBinary,
  rustCatalogAttempt,
  rustCatalogEnabled,
  rustCatalogReady,
  rustCatalogRoute,
  rustCatalogSync,
  rustOpRun,
  rustProtonRun,
  stopRustCatalog,
  useRustCatalog,
} from "./catalog";
import { createSyncCatalog } from "./catalog-sync";
import {
  type RequestOptions,
  RustBridgeBusyError,
  RustBridgeClient,
  RustBridgeCrashError,
  RustBridgeRpcError,
  RustBridgeTimeoutError,
  RustBridgeUnavailableError,
} from "./client";

const missingProbe = { CODEBOT_RUST_CATALOG: "1", CODEBOT_CATALOG_PROBE_BIN: join(tmpdir(), "codebot-missing-probe") };
const text = new TextEncoder();

type Listener = (event: string, payload: unknown) => void;

interface FakeRpc extends CatalogRpc {
  calls: Array<{ method: string; params: unknown; options: RequestOptions | undefined }>;
}

function fakeRpc(
  answer: (method: string, params: unknown, options: RequestOptions | undefined) => unknown,
  listeners?: Set<Listener>,
): FakeRpc {
  const calls: FakeRpc["calls"] = [];
  const rpc: FakeRpc = {
    calls,
    async request(method, params, options) {
      calls.push({ method, params, options });
      return answer(method, params, options);
    },
  };
  if (listeners)
    rpc.onEvent = (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    };
  return rpc;
}

function failingRpc(error: unknown): FakeRpc {
  return fakeRpc(() => {
    throw error;
  });
}

async function withProcessEnv<T>(values: Record<string, string | undefined>, run: () => Promise<T>): Promise<T> {
  const saved = Object.fromEntries(Object.keys(values).map((key) => [key, process.env[key]]));
  const apply = (next: Record<string, string | undefined>) => {
    for (const [key, value] of Object.entries(next)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  };
  apply(values);
  try {
    return await run();
  } finally {
    apply(saved);
  }
}

afterEach(async () => {
  useRustCatalog(null);
  onCatalogFallback(null);
  await stopRustCatalog();
});

describe("rust catalog adapter", () => {
  it("is off unless the flag is set", () => {
    expect(rustCatalogEnabled({})).toBe(false);
    expect(rustCatalogEnabled({ CODEBOT_RUST_CATALOG: "0" })).toBe(false);
    expect(rustCatalogEnabled({ CODEBOT_RUST_CATALOG: "1" })).toBe(true);
    expect(rustCatalogEnabled({ CODEBOT_RUST_CATALOG: " On " })).toBe(true);
    expect(rustCatalogEnabled({ CODEBOT_RUST_CATALOG: "true" })).toBe(true);
  });

  it("uses the override path first", () => {
    expect(resolveCatalogProbeBinary({ CODEBOT_CATALOG_PROBE_BIN: "/x/probe" })).toBe("/x/probe");
  });

  it("does nothing while the flag is off", async () => {
    const rpc = fakeRpc(() => "rust");
    useRustCatalog(rpc);
    const signal = new AbortController().signal;
    expect(await rustCatalogAttempt("catalog:skills.slugify", { name: "A" }, "read", {}, {})).toBeNull();
    expect(rustCatalogSync("catalog:skills.slugify", { name: "A" }, {})).toBeNull();
    expect(await rustOpRun("/bin/op", ["--version"], signal, {})).toBeNull();
    expect(await rustProtonRun("/bin/pass-cli", ["info"], { env: {}, signal, timeoutMs: 1000 }, {})).toBeNull();
    let asked = false;
    const routed = await withProcessEnv({ CODEBOT_RUST_CATALOG: undefined }, () =>
      Effect.runPromise(
        rustCatalogRoute("catalog:skills.slugify", () => {
          asked = true;
          return { name: "A" };
        }),
      ),
    );
    expect(routed).toBeNull();
    expect(asked).toBe(false);
    expect(rpc.calls).toEqual([]);
  });

  it("sends calls through the shared connection", async () => {
    const rpc = fakeRpc((method) => (method === "catalog:skills.slugify" ? "weekly-report" : null));
    useRustCatalog(() => rpc);
    const routed = await rustCatalogAttempt(
      "catalog:skills.slugify",
      { name: "Weekly Report" },
      "read",
      {},
      missingProbe,
    );
    expect(routed).toEqual({ value: "weekly-report" });
    expect(rpc.calls.map(({ method, params }) => [method, params])).toEqual([
      ["catalog:skills.slugify", { name: "Weekly Report" }],
    ]);
  });

  it("routes Effect callers with the abort signal of the fiber", async () => {
    const rpc = fakeRpc(() => ["a"]);
    useRustCatalog(rpc);
    const routed = await withProcessEnv(missingProbe, () =>
      Effect.runPromise(rustCatalogRoute<string[]>("catalog:skills.folderNames", () => ({ directory: "/x" }))),
    );
    expect(routed).toEqual({ value: ["a"] });
    expect(rpc.calls[0]?.params).toEqual({ directory: "/x" });
    expect(rpc.calls[0]?.options?.signal).toBeInstanceOf(AbortSignal);
  });

  it("falls back to the TS code when Rust cannot answer", async () => {
    const reasons: unknown[] = [];
    onCatalogFallback((method, error) => reasons.push([method, error]));
    const errors = [
      new RustBridgeUnavailableError("stopped"),
      new RustBridgeBusyError("busy"),
      new RustBridgeRpcError(-32601, "Method not found"),
      new RustBridgeRpcError(-32602, "Invalid parameters"),
      new RustBridgeRpcError(-32603, "The catalog task failed"),
      new RustBridgeCrashError("crashed"),
      new RustBridgeTimeoutError("slow"),
    ];
    for (const error of errors) {
      useRustCatalog(failingRpc(error));
      expect(await rustCatalogAttempt("catalog:skills.slugify", { name: "A" }, "read", {}, missingProbe)).toBeNull();
    }
    onCatalogFallback(null);
    expect(reasons).toEqual(errors.map((error) => ["catalog:skills.slugify", error]));
    expect(catalogFallsBack(new RustBridgeCrashError("crashed"), "effect")).toBe(false);
    expect(catalogFallsBack(new RustBridgeTimeoutError("slow"), "effect")).toBe(false);
    expect(catalogFallsBack(new RustBridgeRpcError(-32603, "The catalog task failed"), "effect")).toBe(false);
    expect(catalogFallsBack(new RustBridgeRpcError(-32602, "Invalid parameters"), "effect")).toBe(true);
    expect(catalogFallsBack(new RustBridgeUnavailableError("stopped"), "effect")).toBe(true);
    expect(catalogFallsBack(new RustBridgeRpcError(-32000, "failed"))).toBe(false);
    expect(catalogFallsBack(new Error("other"))).toBe(false);
    useRustCatalog(failingRpc(new RustBridgeCrashError("crashed")));
    await expect(rustCatalogAttempt("m", {}, "effect", {}, missingProbe)).rejects.toBeInstanceOf(RustBridgeCrashError);
  });

  it("turns catalog errors into plain errors with the same text", async () => {
    useRustCatalog(failingRpc(new RustBridgeRpcError(-32000, "SKILL.md must begin with YAML frontmatter.")));
    const error = await rustCatalogAttempt("catalog:skills.inspectMarkdown", { markdown: "" }, "read", {}, missingProbe)
      .then(() => null)
      .catch((caught: unknown) => caught);
    expect(error).toBeInstanceOf(Error);
    expect(error).not.toBeInstanceOf(RustBridgeRpcError);
    expect((error as Error).message).toBe("SKILL.md must begin with YAML frontmatter.");
  });

  it("knows which op calls only read", () => {
    expect(opCallKind(["--version"])).toBe("read");
    expect(opCallKind(["account", "list", "--format", "json"])).toBe("read");
    expect(opCallKind(["item", "get", "x"])).toBe("read");
    expect(opCallKind(["item", "create"])).toBe("effect");
    expect(opCallKind(["signin"])).toBe("effect");
  });

  it("sends the op environment and maps aborts to AbortError", async () => {
    const rpc = fakeRpc(() => ({ stdout: "2.30.1\n" }));
    useRustCatalog(rpc);
    const env = { ...missingProbe, PATH: "/usr/bin", EMPTY: undefined };
    const controller = new AbortController();
    expect(await rustOpRun("/bin/op", ["--version"], controller.signal, env)).toEqual({ stdout: "2.30.1\n" });
    expect(rpc.calls[0]?.params).toEqual({
      executable: "/bin/op",
      args: ["--version"],
      env: { ...missingProbe, PATH: "/usr/bin" },
    });
    expect(rpc.calls[0]?.options?.timeoutMs).toBe(150_000);
    controller.abort(new Error("stop"));
    const before = await rustOpRun("/bin/op", ["--version"], controller.signal, env).catch((error: unknown) => error);
    expect(before).toMatchObject({ name: "AbortError", code: "ABORT_ERR" });
    expect(rpc.calls).toHaveLength(1);
    const during = new AbortController();
    let asked: () => void = () => undefined;
    const reached = new Promise<void>((resolve) => {
      asked = resolve;
    });
    useRustCatalog(
      fakeRpc(
        (_method, _params, options) =>
          new Promise((_resolve, reject) => {
            options?.signal?.addEventListener("abort", () => reject(new RustBridgeUnavailableError("cancelled")));
            asked();
          }),
      ),
    );
    const pending = rustOpRun("/bin/op", ["item", "create"], during.signal, env).catch((error: unknown) => error);
    await reached;
    during.abort();
    expect(await pending).toMatchObject({ name: "AbortError", code: "ABORT_ERR" });
    const late = new AbortController();
    const unused = fakeRpc(() => ({ stdout: "" }));
    useRustCatalog(unused);
    const racing = rustOpRun("/bin/op", ["item", "create"], late.signal, env).catch((error: unknown) => error);
    late.abort();
    expect(await racing).toMatchObject({ name: "AbortError", code: "ABORT_ERR" });
    expect(unused.calls).toEqual([]);
  });

  it("streams Proton output of its own request only", async () => {
    const listeners = new Set<Listener>();
    const rpc = fakeRpc((_method, params) => {
      const { stream } = params as { stream: string };
      for (const listener of listeners) {
        listener(CATALOG_OUTPUT_EVENT, { stream: "other", kind: "stdout", text: "not mine" });
        listener(CATALOG_OUTPUT_EVENT, { stream, kind: "stdout", text: "line one\n" });
        listener("catalog:other", { stream, text: "wrong event" });
        listener(CATALOG_OUTPUT_EVENT, { stream, kind: "stderr", text: "line two\n" });
      }
      return { code: 0, stdout: "line one\n", stderr: "line two\n" };
    }, listeners);
    useRustCatalog(rpc);
    const seen: string[] = [];
    const result = await rustProtonRun(
      "/bin/pass-cli",
      ["login"],
      {
        env: { HOME: "/h" },
        signal: new AbortController().signal,
        timeoutMs: 1000,
        onOutput: (chunk) => seen.push(chunk),
      },
      { ...missingProbe, PATH: "/usr/bin" },
    );
    expect(result).toEqual({ code: 0, stdout: "line one\n", stderr: "line two\n" });
    expect(seen).toEqual(["line one\n", "line two\n"]);
    expect(listeners.size).toBe(0);
    expect(rpc.calls[0]?.params).toMatchObject({
      executable: "/bin/pass-cli",
      args: ["login"],
      env: { HOME: "/h" },
      parentEnv: { ...missingProbe, PATH: "/usr/bin" },
      timeoutMs: 1000,
    });
    expect(rpc.calls[0]?.options?.timeoutMs).toBe(31_000);
  });

  it("does not stream through a connection without events", async () => {
    const rpc = fakeRpc(() => ({ code: 0, stdout: "", stderr: "" }));
    useRustCatalog(rpc);
    const options = { env: {}, signal: new AbortController().signal, timeoutMs: 1000, onOutput: () => undefined };
    expect(await rustProtonRun("/bin/pass-cli", ["login"], options, missingProbe)).toBeNull();
    expect(rpc.calls).toEqual([]);
  });

  it("falls back for Proton only when nothing ran", async () => {
    const options = { env: {}, signal: new AbortController().signal, timeoutMs: 1000 };
    useRustCatalog(failingRpc(new RustBridgeUnavailableError("stopped")));
    expect(await rustProtonRun("/bin/pass-cli", ["info"], options, missingProbe)).toBeNull();
    useRustCatalog(failingRpc(new RustBridgeCrashError("crashed")));
    await expect(rustProtonRun("/bin/pass-cli", ["info"], options, missingProbe)).rejects.toBeInstanceOf(
      RustBridgeCrashError,
    );
    useRustCatalog(failingRpc(new RustBridgeRpcError(-32000, "Could not connect Proton Pass. Connect again.")));
    await expect(rustProtonRun("/bin/pass-cli", ["info"], options, missingProbe)).rejects.toThrow(
      "Could not connect Proton Pass. Connect again.",
    );
  });

  it("returns null from the sync helper when the probe is missing", () => {
    expect(rustCatalogSync("catalog:skills.slugify", { name: "A" }, missingProbe)).toBeNull();
  });
});

const binary = resolveCatalogProbeBinary();
const built = existsSync(binary);
const probeEnv = { CODEBOT_RUST_CATALOG: "1", CODEBOT_CATALOG_PROBE_BIN: binary };

describe.skipIf(!built)("rust catalog adapter with the real catalog-probe", () => {
  it("answers typed calls through RustBridgeClient", async () => {
    const client = new RustBridgeClient({ command: binary });
    await client.start();
    try {
      const api = catalogApi(client);
      expect(await api.skillFrontmatter("---\nname: a\ndescription: d\n---\n", "a")).toEqual({ description: "d" });
      expect(await api.isUnsafeArchivePath("../x")).toBe(true);
      const archive = await api.readSkillArchive(
        zipSync({
          "pack/SKILL.md": text.encode("---\nname: pack\ndescription: d\n---\n"),
          "pack/run.sh": text.encode("x"),
        }),
      );
      expect(Object.keys(archive.files)).toEqual(["SKILL.md", "run.sh"]);
      expect(new TextDecoder().decode(archive.files["run.sh"])).toBe("x");
      expect([...archive.executable]).toEqual([]);
      expect((await api.providers()).workspaceFolders).toContain(".claude/skills");
      await expect(client.request("catalog:nope", {})).rejects.toMatchObject({ code: -32601 });
      await expect(client.request("catalog:skills.slugify", { nope: 1 })).rejects.toMatchObject({ code: -32602 });
    } finally {
      await client.stop();
    }
  });

  it("answers sync callers through the helper once it is ready", async () => {
    const fallbacks: unknown[] = [];
    onCatalogFallback((_method, error) => fallbacks.push(error));
    const started = Date.now();
    expect(rustCatalogSync("catalog:skills.slugify", { name: "Early" }, probeEnv)).toBeNull();
    expect(Date.now() - started).toBeLessThan(1_000);
    expect(fallbacks).toEqual([expect.any(RustBridgeBusyError)]);
    expect(await rustCatalogReady(10_000, probeEnv)).toBe(true);
    expect(rustCatalogSync("catalog:skills.slugify", { name: "Weekly Report!" }, probeEnv)).toEqual({
      value: "weekly-report",
    });
    expect(() => rustCatalogSync("catalog:skills.inspectMarkdown", { markdown: "x" }, probeEnv)).toThrow(
      "SKILL.md must begin with YAML frontmatter.",
    );
    expect(rustCatalogSync("catalog:nope", {}, probeEnv)).toBeNull();
    expect(rustCatalogSync("catalog:skills.slugify", { name: "Again" }, probeEnv)).toEqual({ value: "again" });
  });

  it("routes async reads through its own probe when no shared connection is set", async () => {
    const routed = await rustCatalogAttempt(
      "catalog:memory.sitesForHost",
      { value: "a.b.example.com" },
      "read",
      {},
      probeEnv,
    );
    expect(routed).toEqual({ value: ["a.b.example.com", "b.example.com", "example.com"] });
  });
});

describe.skipIf(process.platform === "win32")("sync helper start", () => {
  let folder = "";
  const helper = (name: string, body: string) => {
    const file = join(folder, name);
    writeFileSync(file, `#!/bin/sh\n${body}\n`);
    chmodSync(file, 0o755);
    return { CODEBOT_RUST_CATALOG: "1", CODEBOT_CATALOG_PROBE_BIN: file };
  };

  beforeAll(() => {
    folder = mkdtempSync(join(tmpdir(), "codebot-catalog-sync-"));
  });

  afterAll(() => {
    rmSync(folder, { recursive: true, force: true });
  });

  it("never blocks on a helper that does not get ready", async () => {
    const env = helper("silent", "exec sleep 30");
    const fallbacks: unknown[] = [];
    onCatalogFallback((_method, error) => fallbacks.push(error));
    const started = Date.now();
    expect(rustCatalogSync("catalog:skills.slugify", { name: "A" }, env)).toBeNull();
    expect(await rustCatalogReady(300, env)).toBe(false);
    expect(rustCatalogSync("catalog:skills.slugify", { name: "B" }, env)).toBeNull();
    expect(Date.now() - started).toBeLessThan(5_000);
    expect(fallbacks).toEqual([expect.any(RustBridgeBusyError), expect.any(RustBridgeBusyError)]);
  });

  it("drops a helper that stops and starts a new one", async () => {
    const env = helper("exits", "exit 0");
    const fallbacks: unknown[] = [];
    onCatalogFallback((_method, error) => fallbacks.push(error));
    expect(await rustCatalogReady(5_000, env)).toBe(false);
    expect(rustCatalogSync("catalog:skills.slugify", { name: "A" }, env)).toBeNull();
    expect(fallbacks).toEqual([expect.any(RustBridgeUnavailableError)]);
    expect(rustCatalogSync("catalog:skills.slugify", { name: "B" }, env)).toBeNull();
    expect(fallbacks[1]).toBeInstanceOf(RustBridgeBusyError);
  });

  it("times out a helper that does not answer", async () => {
    const file = join(folder, "mute");
    writeFileSync(file, '#!/bin/sh\necho \'{"event":"$/ready","payload":{}}\'\nexec cat > /dev/null\n');
    chmodSync(file, 0o755);
    const sync = createSyncCatalog({ binary: file, timeoutMs: 300 });
    try {
      expect(await sync.ready(5_000)).toBe(true);
      expect(() => sync.call("catalog:skills.slugify", { name: "A" })).toThrow(RustBridgeTimeoutError);
      expect(() => sync.call("catalog:skills.slugify", { name: "B" })).toThrow(RustBridgeUnavailableError);
    } finally {
      sync.close();
    }
  });
});

describe.skipIf(!built || process.platform === "win32")("CLI runs through the real catalog-probe", () => {
  let folder = "";
  const script = (name: string, body: string) => {
    const file = join(folder, name);
    writeFileSync(file, `#!/bin/sh\n${body}\n`);
    chmodSync(file, 0o755);
    return file;
  };

  beforeAll(() => {
    folder = mkdtempSync(join(tmpdir(), "codebot-catalog-cli-"));
  });

  afterAll(() => {
    rmSync(folder, { recursive: true, force: true });
  });

  it("runs op and reports its failures", async () => {
    const signal = new AbortController().signal;
    const env = { ...probeEnv, OP_SERVICE_ACCOUNT_TOKEN: "secret", KEEP: "kept" };
    const version = script("op-version", 'echo "2.30.1"');
    expect(await rustOpRun(version, ["--version"], signal, env)).toEqual({ stdout: "2.30.1\n" });
    const identity = script("op-env", 'printf "%s|%s" "$OP_SERVICE_ACCOUNT_TOKEN" "$KEEP"');
    expect(await rustOpRun(identity, ["account", "list"], signal, env)).toEqual({ stdout: "|kept" });
    const unreachable = script("op-unreachable", 'echo "[ERROR] cannot connect to 1Password app" >&2\nexit 1');
    expect(await rustOpRun(unreachable, ["account", "list"], signal, env)).toEqual({
      failure: { kind: "appUnreachable", stderr: "[ERROR] cannot connect to 1Password app\n" },
    });
    const forbidden = script("op-forbidden", 'echo "first" >&2\necho "[ERROR] (403) Forbidden" >&2\nexit 1');
    expect(await rustOpRun(forbidden, ["item", "get", "x"], signal, env)).toEqual({
      failure: { kind: "cli", detail: "[ERROR] (403) Forbidden", forbidden: true },
    });
  });

  it("stops op when the caller aborts", async () => {
    const slow = script("op-slow", "sleep 30");
    const controller = new AbortController();
    const started = Date.now();
    const pending = rustOpRun(slow, ["item", "create"], controller.signal, probeEnv).catch((error: unknown) => error);
    setTimeout(() => controller.abort(), 200);
    expect(await pending).toMatchObject({ name: "AbortError" });
    expect(Date.now() - started).toBeLessThan(10_000);
  });

  it("runs Proton with a clean environment and streams its output", async () => {
    const cli = script("pass-cli", 'echo "one"\necho "two" >&2\nprintf "%s|%s" "$HOME" "$SECRET_FROM_PARENT"\nexit 3');
    const seen: string[] = [];
    const result = await rustProtonRun(
      cli,
      ["login"],
      {
        env: { HOME: folder },
        signal: new AbortController().signal,
        timeoutMs: 10_000,
        onOutput: (chunk) => seen.push(chunk),
      },
      { ...probeEnv, SECRET_FROM_PARENT: "leak" },
    );
    expect(result).toEqual({ code: 3, stdout: `one\n${folder}|`, stderr: "two\n" });
    expect(seen.join("")).toContain("one\n");
    expect(seen.join("")).toContain("two\n");
  });
});
