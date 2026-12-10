// biome-ignore-all lint: fixture recorder script, run by hand.
// Shared driver of the Muse recordings: runs data steps against the real TS MuseAgentClient and the scripted fake
// `muse serve` (tests/muse/fake-muse.cjs). The Rust replay (tests/muse_replay.rs) runs the same steps.
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { Effect } from "effect";
import { readMuseAccount } from "../../../../src/backend/agent/muse-login";
import { RequestTimeoutError } from "../../../../src/backend/agent-client";
import { runCauseEffect } from "../../../../src/backend/effect-boundary";
import { MuseAgentClient } from "../../../../src/backend/muse-client";
import { providerFailure } from "../../../../src/backend/provider-client-effects";

export type Json = Record<string, unknown>;
export interface Setup {
  apiKey?: string;
  agentEnv?: Record<string, string>;
  profileGeneration?: boolean;
  requestTimeoutMs?: number;
  readAccount?: "driver" | "fails";
  missingExecutable?: boolean;
}
export interface Scenario {
  name: string;
  script: Json;
  setup?: Setup;
  steps: Json[];
}

const here = import.meta.dirname;
export const fixtures = resolve(here, "../fixtures");
const fake = resolve(here, "../muse/fake-muse.cjs");
const dataRoot = process.env.OBC
  ? join(process.env.OBC, "data", "muse-client")
  : resolve(here, "../../../../.muse-data");
export const PNG = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
  "base64",
);

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g;

export function normalize(value: unknown, paths: string[]): unknown {
  const ids = new Map<string, string>();
  const text = (input: string) => {
    let output = input;
    for (const path of paths) output = output.replaceAll(path, "<ws>");
    return output.replace(UUID, (id) => {
      if (!ids.has(id)) ids.set(id, `<uuid-${ids.size + 1}>`);
      return ids.get(id) as string;
    });
  };
  const walk = (entry: unknown): unknown => {
    if (typeof entry === "string") return text(entry);
    if (Array.isArray(entry)) return entry.map(walk);
    if (entry && typeof entry === "object")
      return Object.fromEntries(Object.entries(entry).map(([key, inner]) => [text(key), walk(inner)]));
    return entry;
  };
  return walk(value);
}

function lookup(root: unknown, dotted: string): unknown {
  let value = root;
  for (const part of dotted.split(".")) {
    if (value === null || value === undefined) return undefined;
    value = (value as Json)[part];
  }
  return value;
}

function fill(value: unknown, results: Map<number, unknown>, ws: string): unknown {
  if (typeof value === "string") {
    const step = /^\$s(\d+)\.(.+)$/u.exec(value);
    if (step) return lookup(results.get(Number(step[1])), step[2] as string);
    return value.replaceAll("$ws", ws);
  }
  if (Array.isArray(value)) return value.map((entry) => fill(entry, results, ws));
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([key, entry]) => [key, fill(entry, results, ws)]));
  return value;
}

function failure(error: unknown): Json {
  const message = error instanceof Error ? error.message : String(error);
  return { error: message, ...(error instanceof RequestTimeoutError ? { timeout: true } : {}) };
}

export async function record(scenario: Scenario): Promise<void> {
  const setup = scenario.setup ?? {};
  const dir = join(dataRoot, "rec", scenario.name);
  rmSync(dir, { recursive: true, force: true });
  const logs = join(dir, "log");
  const ws = join(dir, "ws");
  mkdirSync(logs, { recursive: true });
  mkdirSync(ws, { recursive: true });
  mkdirSync(join(dir, "bin"), { recursive: true });
  writeFileSync(join(ws, "pic.png"), PNG);
  const executable = join(dir, "bin", "muse");
  copyFileSync(fake, executable);
  chmodSync(executable, 0o755);
  writeFileSync(join(dir, "script.json"), JSON.stringify(scenario.script));
  process.env.FAKE_MUSE_SCRIPT = join(dir, "script.json");
  process.env.FAKE_MUSE_LOG = logs;
  const cli = {
    executable: setup.missingExecutable ? join(dir, "bin", "missing-muse") : executable,
    version: "1.0.0",
    source: "system" as const,
  };
  const readAccount =
    setup.readAccount === "driver"
      ? () =>
          readMuseAccount({ cli, apiKey: setup.apiKey ?? null, extraEnv: { ...setup.agentEnv } }).pipe(
            Effect.mapError(providerFailure),
          )
      : setup.readAccount === "fails"
        ? () => Effect.fail(providerFailure(new Error("account read failed")))
        : undefined;
  const client = new MuseAgentClient(cli, {
    requestTimeoutMs: setup.requestTimeoutMs ?? 5_000,
    apiKey: () => setup.apiKey ?? null,
    extraEnv: () => ({ ...setup.agentEnv }),
    ...(setup.profileGeneration ? { profileGeneration: true } : {}),
    ...(readAccount ? { readAccount } : {}),
  });
  const events: Json[] = [];
  const requests: Array<{ id: string | number }> = [];
  client.on("notification", (note) => events.push({ notification: note.method, params: note.params as Json }));
  client.on("request", (request) => {
    events.push({ request: request.method, id: request.id, params: request.params as Json });
    requests.push(request);
    request.signal?.addEventListener("abort", () => events.push({ cancelled: request.id }));
  });
  client.on("diagnostic", (message, origin) =>
    events.push({ diagnostic: message, ...(origin ? { duringStop: origin.duringStop } : {}) }),
  );
  client.on("exit", (error) => events.push({ exit: error.message }));
  const results: Json[] = [];
  const values = new Map<number, unknown>();
  const matcher = (name: string) => (event: Json) => {
    if (name === "exit") return "exit" in event;
    if (name === "cancelled") return "cancelled" in event;
    if (name === "diagnostic") return "diagnostic" in event;
    if (name.startsWith("request:")) return event.request === name.slice(8);
    return event.notification === name;
  };
  let stopped = false;
  client.start();
  for (const [index, step] of scenario.steps.entries()) {
    const run = async (operation: () => Promise<unknown>) => {
      try {
        const value = await operation();
        values.set(index, value);
        results.push({ step: index, ok: value === undefined ? null : value });
      } catch (error) {
        results.push({ step: index, ...failure(error) });
      }
    };
    if (typeof step.request === "string") {
      const params = fill(step.params ?? {}, values, ws);
      await run(() =>
        runCauseEffect(
          client.request(step.request as string, params, (value) => value, step.timeoutMs as number | undefined),
        ),
      );
    } else if (typeof step.respond === "number") {
      const request = requests[step.respond];
      if (request) client.respond(request.id, fill(step.result ?? {}, values, ws));
    } else if (typeof step.respondError === "number") {
      const request = requests[step.respondError];
      if (request) client.respondError(request.id, { code: -32000, message: String(step.message ?? "refused") });
    } else if (typeof step.wait === "string") {
      const test = matcher(step.wait);
      const count = (step.count as number | undefined) ?? 1;
      const deadline = Date.now() + 10_000;
      while (events.filter(test).length < count && Date.now() < deadline)
        await new Promise((done) => setTimeout(done, 5));
      if (events.filter(test).length < count) results.push({ step: index, waitTimedOut: step.wait });
    } else if (typeof step.sleep === "number") {
      await new Promise((done) => setTimeout(done, step.sleep as number));
    } else if (typeof step.release === "string") {
      const id = fill(step.release, values, ws) as string;
      await run(() => runCauseEffect(client.releaseThread(id)));
    } else if (typeof step.readHistory === "string") {
      const threadId = fill(step.readHistory, values, ws) as string;
      const fragments: unknown[] = [];
      await run(async () => {
        await runCauseEffect(
          client.readHistory({ threadId, items: (step.items as "full" | "none") ?? "full" }, (fragment) =>
            Effect.sync(() => {
              fragments.push(fragment);
              return true;
            }),
          ),
        );
        return fragments;
      });
    } else if (step.canRelease) {
      await run(async () => client.canReleaseProcess());
    } else if (step.stop) {
      await run(() => runCauseEffect(client.stop()));
      stopped = true;
    }
  }
  if (!stopped) await runCauseEffect(client.stop()).catch(() => undefined);
  await new Promise((done) => setTimeout(done, 300));
  const procs: unknown[][] = [];
  for (let index = 1; existsSync(join(logs, `proc-${index}.jsonl`)); index += 1)
    procs.push(
      readFileSync(join(logs, `proc-${index}.jsonl`), "utf8")
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line)),
    );
  const paths = [realpathSync(ws), ws];
  const fixture = {
    name: scenario.name,
    setup,
    script: scenario.script,
    steps: scenario.steps,
    recorded: normalize({ procs, events, results }, paths),
  };
  writeFileSync(join(fixtures, `muse-${scenario.name}.json`), `${JSON.stringify(fixture, null, 1)}\n`);
  console.log(`${scenario.name}: ${procs.length} processes, ${events.length} events, ${results.length} results`);
}
