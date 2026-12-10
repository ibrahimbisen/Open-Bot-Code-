// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records tests/fixtures/ts-models.json from the REAL TypeScript VoiceModelService (src/main/voice-model-service.ts):
// model downloads against a local mock HTTP server (raw HTTP/1.1 on 127.0.0.1, small made-up files; no real model,
// no real address). Each case gives the files of the model, the files already in its folder, the mock answers per
// path (status, size, fill byte, chunk size, pause, a hang after some bytes, a redirect) and steps (a service call
// in the foreground or the background, waiting for a progress value, changing a file or a route, awaiting a
// background call). After each step the case records the answer, the `status` events, the paths that the mock got and
// the files of the folder (a background call records nothing: the next step shows what it did). A prepare after
// `shutdown` is left out: the Electron app calls `shutdown` only at its quit, and the closed scope then refuses every
// call ("All fibers interrupted without error"). tests/models_parity.rs replays the cases against the Rust `ModelService` with the same mock
// (tests/common). Run from the repo root:
//   $OBC/tools/heavy.sh bun crates/voice/tests/ts/record-models.ts
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer, type Server, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Effect } from "effect";
import { errorReference } from "../../../../packages/user-errors/src/reference";
import { VoiceModelService } from "../../../../src/main/voice-model-service";

const fixtures = resolve(import.meta.dir, "../fixtures");

/** A made-up file: `size` bytes of `fill`. */
interface Body {
  size: number;
  fill: number;
}

/** A mock answer. A body is `size` bytes of `fill`, sent in `chunk`-byte parts with `pauseMs` between them. */
interface Answer {
  status?: number;
  headers?: [string, string][];
  size?: number;
  fill?: number;
  chunk?: number;
  pauseMs?: number;
  /** Stop after this many body bytes and keep the connection open. */
  hangAfter?: number;
}

type Call = "status" | "prepare" | "cancel" | "shutdown" | "remove" | "removeRetired";

type Step =
  | { call: Call; background?: boolean }
  | { waitFor: number }
  | { write: string; size: number; fill: number }
  | { route: string; answer: Answer }
  | { await: number };

interface ModelCase {
  name: string;
  modelId: string;
  files: (Body & { name: string })[];
  before?: Record<string, Body>;
  routes: Record<string, Answer>;
  steps: Step[];
}

const bytes = ({ size, fill }: Body) => Buffer.alloc(size, fill);
const sha256 = (body: Buffer) => createHash("sha256").update(body).digest("hex");
const ok = (size: number, fill: number, more: Answer = {}): Answer => ({
  size,
  fill,
  chunk: 1000,
  pauseMs: 25,
  ...more,
});

const TWO = [
  { name: "a.onnx", size: 3000, fill: 7 },
  { name: "b.txt", size: 1000, fill: 9 },
];
const TWO_ROUTES = { "/a.onnx": ok(3000, 7), "/b.txt": ok(1000, 9) };

const CASES: ModelCase[] = [
  {
    name: "a missing model downloads with progress and becomes ready",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    routes: TWO_ROUTES,
    steps: [{ call: "status" }, { call: "prepare" }, { call: "prepare" }, { call: "status" }, { call: "cancel" }],
  },
  {
    name: "a verified file is not downloaded again",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    before: { "a.onnx": { size: 3000, fill: 7 } },
    routes: TWO_ROUTES,
    steps: [{ call: "status" }, { call: "prepare" }],
  },
  {
    name: "a wrong file is downloaded again",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    before: {
      "a.onnx": { size: 3000, fill: 8 },
      "b.txt": { size: 999, fill: 9 },
      "a.onnx.part": { size: 10, fill: 1 },
    },
    routes: TWO_ROUTES,
    steps: [{ call: "status" }, { call: "prepare" }],
  },
  {
    name: "a 404",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    routes: { "/a.onnx": { status: 404, size: 9, fill: 32 } },
    steps: [{ call: "prepare" }, { call: "status" }],
  },
  {
    name: "a wrong hash",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    routes: { "/a.onnx": ok(3000, 6), "/b.txt": ok(1000, 9) },
    steps: [{ call: "prepare" }],
  },
  {
    name: "a short body",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    routes: { "/a.onnx": ok(2999, 7), "/b.txt": ok(1000, 9) },
    steps: [{ call: "prepare" }],
  },
  {
    name: "a body that is too large",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    routes: { "/a.onnx": ok(4000, 7), "/b.txt": ok(1000, 9) },
    steps: [{ call: "prepare" }],
  },
  {
    name: "the second file fails, then a new try downloads only it",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    routes: { "/a.onnx": ok(3000, 7), "/b.txt": { status: 500 } },
    steps: [{ call: "prepare" }, { route: "/b.txt", answer: ok(1000, 9) }, { call: "prepare" }],
  },
  {
    name: "a redirect is followed",
    modelId: "parakeet-tdt-0.6b-v3",
    files: [{ name: "a.onnx", size: 2000, fill: 5 }],
    routes: { "/a.onnx": { status: 302, headers: [["Location", "/moved/a.onnx"]] }, "/moved/a.onnx": ok(2000, 5) },
    steps: [{ call: "prepare" }],
  },
  {
    name: "two prepares share one download",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    routes: TWO_ROUTES,
    steps: [{ call: "prepare", background: true }, { call: "prepare", background: true }, { await: 0 }, { await: 1 }],
  },
  {
    name: "cancel stops a running download",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    routes: { "/a.onnx": ok(3000, 7, { hangAfter: 2000 }), "/b.txt": ok(1000, 9) },
    steps: [
      { call: "prepare", background: true },
      { waitFor: 50 },
      { call: "cancel" },
      { await: 0 },
      { call: "status" },
    ],
  },
  {
    name: "cancel with nothing running reads the status",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    routes: TWO_ROUTES,
    steps: [{ call: "cancel" }],
  },
  {
    name: "a prepare after a cancel downloads again",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    routes: { "/a.onnx": ok(3000, 7, { hangAfter: 1000 }), "/b.txt": ok(1000, 9) },
    steps: [
      { call: "prepare", background: true },
      { waitFor: 25 },
      { call: "cancel" },
      { await: 0 },
      { route: "/a.onnx", answer: ok(3000, 7) },
      { call: "prepare" },
    ],
  },
  {
    name: "shutdown stops a running download and later prepares",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    routes: { "/a.onnx": ok(3000, 7, { hangAfter: 1000 }), "/b.txt": ok(1000, 9) },
    steps: [
      { call: "prepare", background: true },
      { waitFor: 25 },
      { call: "shutdown" },
      { await: 0 },
      { call: "status" },
    ],
  },
  {
    name: "remove deletes the folder after the host ends",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    routes: TWO_ROUTES,
    steps: [{ call: "prepare" }, { call: "remove" }, { call: "status" }, { call: "remove" }],
  },
  {
    name: "remove during a download cancels it",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    routes: { "/a.onnx": ok(3000, 7, { hangAfter: 2000 }), "/b.txt": ok(1000, 9) },
    steps: [{ call: "prepare", background: true }, { waitFor: 50 }, { call: "remove" }, { await: 0 }],
  },
  {
    name: "retired files go once the model is complete",
    modelId: "whisper-turbo",
    files: [{ name: "turbo-encoder.int8.onnx", size: 1500, fill: 3 }],
    before: { "turbo-decoder.int8.onnx": { size: 5, fill: 1 } },
    routes: { "/turbo-encoder.int8.onnx": ok(1500, 3) },
    steps: [
      { call: "removeRetired" },
      { call: "prepare" },
      { write: "turbo-decoder.int8.onnx", size: 5, fill: 1 },
      { call: "removeRetired" },
    ],
  },
  {
    name: "a changed file is checked again",
    modelId: "parakeet-tdt-0.6b-v3",
    files: TWO,
    routes: TWO_ROUTES,
    steps: [
      { call: "prepare" },
      { write: "b.txt", size: 1000, fill: 8 },
      { call: "status" },
      { call: "prepare" },
      { call: "status" },
    ],
  },
];

interface Mock {
  origin: string;
  paths: string[];
  routes: Record<string, Answer>;
  close(): Promise<void>;
}

/** Raw HTTP/1.1, as tests/common/mod.rs: one request per connection, the answer of its path or a 404. */
async function mock(initial: Record<string, Answer>): Promise<Mock> {
  const paths: string[] = [];
  const routes = { ...initial };
  const sockets = new Set<Socket>();
  const server: Server = createServer((socket) => {
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
    socket.on("error", () => {});
    let received = Buffer.alloc(0);
    let done = false;
    socket.on("data", async (chunk) => {
      if (done) return;
      received = Buffer.concat([received, chunk]);
      const end = received.indexOf("\r\n\r\n");
      if (end < 0) return;
      done = true;
      const [, path = ""] = received.subarray(0, end).toString("latin1").split("\r\n")[0]?.split(" ") ?? [];
      paths.push(path);
      const answer = routes[path] ?? { status: 404 };
      const body = Buffer.alloc(answer.size ?? 0, answer.fill ?? 0);
      const lines = [`HTTP/1.1 ${answer.status ?? 200} X`, "Connection: close"];
      const given = answer.headers ?? [];
      if (!given.some(([name]) => name.toLowerCase() === "content-length"))
        lines.push(`Content-Length: ${body.length}`);
      for (const [name, value] of given) lines.push(`${name}: ${value}`);
      socket.write(`${lines.join("\r\n")}\r\n\r\n`, "latin1");
      const size = Math.max(1, answer.chunk ?? 64 * 1024);
      let sent = 0;
      for (let at = 0; at < body.length; at += size) {
        if (answer.hangAfter !== undefined && sent >= answer.hangAfter) return;
        const part = body.subarray(at, at + size);
        if (socket.destroyed) return;
        socket.write(part);
        sent += part.length;
        if (answer.pauseMs) await new Promise((done) => setTimeout(done, answer.pauseMs));
      }
      if (answer.hangAfter !== undefined && sent >= answer.hangAfter) return;
      socket.end();
    });
  });
  await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready));
  const port = (server.address() as { port: number }).port;
  return {
    origin: `http://127.0.0.1:${port}`,
    paths,
    routes,
    close: () =>
      new Promise((closed) => {
        for (const socket of sockets) socket.destroy();
        server.close(() => closed());
      }),
  };
}

function failure(error: unknown) {
  const cause = error instanceof Error && "cause" in error && error.cause instanceof Error ? error.cause : error;
  return {
    error: cause instanceof Error ? cause.message : String(cause),
    reference: errorReference(cause) ?? null,
  };
}

/** The outcome of an effect: `{result}` or `{error, reference}`. */
async function outcome(effect: Effect.Effect<unknown, unknown>) {
  try {
    return { result: (await Effect.runPromise(effect)) ?? null };
  } catch (error) {
    const squashed =
      (error as { [key: symbol]: unknown })?.constructor?.name === "FiberFailure" ? (error as any).cause : error;
    return failure(squashed);
  }
}

/** The files of the folder, sorted, with their sizes; null when the folder does not exist. */
function folderFiles(folder: string): Record<string, number> | null {
  if (!existsSync(folder)) return null;
  return Object.fromEntries(
    readdirSync(folder)
      .sort()
      .map((name) => [name, statSync(join(folder, name)).size]),
  );
}

const settle = (ms: number) => new Promise((done) => setTimeout(done, ms));

async function recordCase(test: ModelCase) {
  const scratch = mkdtempSync(join(tmpdir(), "voice-models-record-"));
  const server = await mock(test.routes);
  try {
    const folder = join(scratch, "model");
    if (test.before) {
      mkdirSync(folder, { recursive: true });
      for (const [name, body] of Object.entries(test.before)) writeFileSync(join(folder, name), bytes(body));
    }
    const files = test.files.map((file) => ({
      name: file.name,
      url: `https://models.test/${file.name}`,
      bytes: file.size,
      sha256: sha256(bytes(file)),
    }));
    const service = new VoiceModelService({
      modelId: test.modelId as never,
      directory: folder,
      files,
      fetch: (input, init) => fetch(String(input).replace("https://models.test", server.origin), init),
    });
    const events: unknown[] = [];
    service.on("status", (status) => events.push({ ...status }));
    let ended = 0;
    const background: Promise<unknown>[] = [];
    const run = (call: Call): Promise<unknown> => {
      switch (call) {
        case "status":
          return outcome(service.getStatus());
        case "prepare":
          return outcome(service.prepare());
        case "cancel":
          return outcome(service.cancel());
        case "shutdown":
          return outcome(service.shutdown());
        case "remove":
          return outcome(service.remove(Effect.sync(() => void (ended += 1))));
        case "removeRetired":
          return outcome(service.removeRetiredFiles());
      }
    };
    const after = [];
    let seenEvents = 0;
    let seenPaths = 0;
    for (const step of test.steps) {
      let answer: unknown = null;
      if ("call" in step) {
        if (step.background) background.push(run(step.call));
        else answer = await run(step.call);
      }
      if ("waitFor" in step) {
        for (let tries = 0; !events.some((event: any) => (event.progress ?? -1) >= step.waitFor); tries += 1) {
          if (tries > 1000) throw new Error(`${test.name}: no progress ${step.waitFor}`);
          await settle(10);
        }
        await settle(150);
      }
      if ("write" in step) writeFileSync(join(folder, step.write), bytes(step));
      if ("route" in step) server.routes[step.route] = step.answer;
      if ("await" in step) answer = await background[step.await];
      if ("call" in step && step.background) {
        // What a running download has done by now depends on timing: the next step shows it.
        after.push(null);
        continue;
      }
      await settle(20);
      after.push({
        answer,
        events: events.slice(seenEvents),
        paths: server.paths.slice(seenPaths),
        files: folderFiles(folder),
        hostEnded: ended,
      });
      seenEvents = events.length;
      seenPaths = server.paths.length;
    }
    return JSON.parse(
      JSON.stringify({ ...test, sha256: Object.fromEntries(files.map((file) => [file.name, file.sha256])), after }),
    );
  } finally {
    await server.close();
    rmSync(scratch, { recursive: true, force: true });
  }
}

const recorded = [];
for (const test of CASES) recorded.push(await recordCase(test));
writeFileSync(resolve(fixtures, "ts-models.json"), `${JSON.stringify({ cases: recorded }, null, 1)}\n`);
console.log(`recorded ${recorded.length} model download cases`);
process.exit(0);
