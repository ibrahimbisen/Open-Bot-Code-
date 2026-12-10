// biome-ignore-all lint: parity probe, run by the parity tests only.
// The Electron local server child (src/main/local-server-child.ts) as a probe: the real `takeLocalServerChildEnvironment`,
// `openLocalServerControl`, `LocalServerMembers`, `LocalServerMarketplace`, `startLocalServerChild`,
// `reportLocalServerWorkingAgents` and `onJsonLines`, wired as src/main/index.ts and application-services.ts wire them
// in a child (the quit on SIGINT/SIGTERM/SIGHUP and on the end or error of the control input, the control flowing from
// the start, the publisher), with fake services. Same folder, config, triggers and log as the Rust probe
// (src/bin/probe.rs), so both children give the same transcript.
//   node --import tsx crates/local-server/tools/ts-child.ts --user-data-dir=<folder>   (CODEBOT_LOCAL_SERVER_PROBE=<dir>)
// The 30 s and 60 s time limits of the relays are read by Effect through `setTimeout`; `membersTimeoutMs` and
// `marketplaceTimeoutMs` of the config shorten exactly those two delays.

import { EventEmitter } from "node:events";
import { appendFileSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { Effect } from "effect";
import {
  formatLocalServerMembersRequest,
  LOCAL_SERVER_ENVIRONMENT,
  LocalServerMarketplace,
  LocalServerMembers,
  openLocalServerControl,
  reportLocalServerWorkingAgents,
  startLocalServerChild,
  takeLocalServerChildEnvironment,
} from "../../../src/main/local-server-child";
import { RemoteWorkflowError } from "../../../src/main/remote-service-effects";
import { onJsonLines } from "../../../src/main/rust-bridge/json-lines";

const folder = process.env.CODEBOT_LOCAL_SERVER_PROBE;
if (!folder) {
  process.stderr.write("CODEBOT_LOCAL_SERVER_PROBE is not set\n");
  process.exit(2);
}
const log = (entry: unknown) => appendFileSync(join(folder, "log.jsonl"), `${JSON.stringify(entry)}\n`);
const message = (cause: unknown) => (cause instanceof Error ? cause.message : String(cause));
const failure = (error: unknown) =>
  message(error !== null && typeof error === "object" && "cause" in error ? error.cause : error);

let config: Record<string, unknown> = {};
try {
  config = JSON.parse(readFileSync(join(folder, "config.json"), "utf8"));
} catch {}
const text = (name: string, fallback: string): string | null =>
  name in config ? (typeof config[name] === "string" ? (config[name] as string) : null) : fallback;
const fail = (name: string) =>
  typeof config[name] === "string"
    ? Effect.fail(new RemoteWorkflowError({ cause: new Error(config[name] as string) }))
    : Effect.void;
const identity =
  "identity" in config
    ? (config.identity as Record<string, string> | null)
    : {
        serverId: "server-on-this-computer",
        serverName: "Design studio",
        fingerprint: "fingerprint-1",
        publicKey: "public-key-1",
      };

const realSetTimeout = globalThis.setTimeout;
const shortened: Record<number, unknown> = { 30_000: config.membersTimeoutMs, 60_000: config.marketplaceTimeoutMs };
globalThis.setTimeout = ((handler: () => void, delay?: number, ...rest: unknown[]) => {
  const short = delay === undefined ? undefined : shortened[delay];
  return realSetTimeout(handler, typeof short === "number" ? short : delay, ...rest);
}) as typeof setTimeout;

// index.ts: `commandLineUserDataDirectory` and `takeLocalServerChildEnvironment` at the top of the main module.
const switches = process.argv.slice(2).filter((argument) => argument.startsWith("--user-data-dir="));
const userData = (switches.at(-1)?.slice("--user-data-dir=".length) ?? "").trim();
const child = takeLocalServerChildEnvironment(process.env, userData);
log({
  event: "start",
  child: child !== null,
  left: Object.values(LOCAL_SERVER_ENVIRONMENT).filter((name) => process.env[name] !== undefined),
  userData,
});
if (!child) {
  log({ event: "exit", code: 0 });
  process.exit(0);
}

let quitting = false;
const quit = () => {
  if (quitting) return;
  quitting = true;
  log({ event: "exit", code: 0 });
  process.exit(0);
};
const control = openLocalServerControl(process.platform, (cause) =>
  log({ event: "error", message: "The local server has no control pipe from the desktop app:", error: message(cause) }),
);
process.once("SIGINT", quit);
process.once("SIGTERM", quit);
process.once("SIGHUP", quit);
if (control) {
  control.once("end", quit);
  control.once("error", quit);
  control.resume();
} else quit();

let configured = config.configured === true;
let working: unknown[] = [];
const agentEvents = new EventEmitter();
const teamStore = {
  get configured() {
    return configured;
  },
  configure: (serverName: string, username: string, password: string) =>
    Effect.suspend(() => {
      log({ call: "configure", serverName, username, password });
      return fail("configureError").pipe(
        Effect.andThen(
          Effect.sync(() => {
            configured = true;
            return {};
          }),
        ),
      );
    }),
  getIdentity: () => identity,
  getOwnerMemberId: () => text("ownerMemberId", "owner-member-1"),
};
const host = {
  startLoopbackOnly: () =>
    Effect.suspend(() => {
      log({ call: "startLoopbackOnly" });
      return Effect.sleep(typeof config.startDelayMs === "number" ? config.startDelayMs : 0).pipe(
        Effect.andThen(fail("startError")),
        Effect.as({ apiUrl: text("apiUrl", "http://127.0.0.1:45123") }),
      );
    }),
  applyAccountDirectory: (members: unknown[]) =>
    Effect.suspend(() => {
      log({ call: "applyAccountDirectory", members });
      return fail("applyError");
    }),
  publishLocalServer: () =>
    Effect.suspend(() => {
      log({ call: "publishLocalServer" });
      return Effect.sleep(typeof config.publishDelayMs === "number" ? config.publishDelayMs : 0).pipe(
        Effect.andThen(Effect.sync(() => log({ call: "publishLocalServer.done" }))),
        Effect.andThen(fail("publishError")),
      );
    }),
  unpublishLocalServer: () =>
    Effect.suspend(() => {
      log({ call: "unpublishLocalServer" });
      return fail("unpublishError");
    }),
};
const centralAuth = {
  useHostCredential: (hostId: string, machineToken: string | null) =>
    log({ call: "useHostCredential", hostId, machineToken }),
};
const signalIngress = { reconnect: () => log({ call: "reconnect" }) };
const eventsRuntime = {
  setAccountPrincipal: () => log({ call: "setAccountPrincipal" }),
  syncRoutes: () => log({ call: "syncRoutes" }),
};

const members = new LocalServerMembers(() => process.stdout.write(formatLocalServerMembersRequest()));
const marketplace = new LocalServerMarketplace(
  (line) => process.stdout.write(line),
  (path) => new URL(path, "https://api.codebot.example").toString(),
);

function trigger(value: Record<string, unknown>): void {
  if ("members" in value) {
    const tag = value.members;
    void Effect.runPromise(
      members.list().pipe(
        Effect.match({
          onSuccess: (ok) => log({ result: "members", tag, ok }),
          onFailure: (error) => log({ result: "members", tag, error: failure(error) }),
        }),
      ),
    );
  } else if ("marketplace" in value) {
    const request = value.marketplace as Record<string, unknown>;
    const tag = request.tag ?? null;
    const path = typeof request.path === "string" ? request.path : "";
    const read: Effect.Effect<unknown, unknown> =
      request.download === true
        ? marketplace.downloadAuthorized(path).pipe(Effect.map((bytes) => Buffer.from(bytes).toString("hex")))
        : marketplace.requestAuthorized(
            path,
            {
              ...(typeof request.method === "string" ? { method: request.method } : {}),
              ...(typeof request.body === "string" ? { body: request.body } : {}),
            },
            (answer) => answer,
          );
    void Effect.runPromise(
      read.pipe(
        Effect.match({
          onSuccess: (ok) => log({ result: "marketplace", tag, ok: ok === undefined ? null : ok }),
          onFailure: (error) => log({ result: "marketplace", tag, error: failure(error) }),
        }),
      ),
    );
  } else if (Array.isArray(value.working)) {
    working = value.working;
  } else if (typeof value.event === "string") {
    agentEvents.emit(value.event, { type: "probe" });
  } else if (typeof value.exit === "number") {
    log({ event: "crash", code: value.exit });
    process.exit(value.exit);
  }
}

const triggers = join(folder, "triggers");
const readTriggers = () => {
  let names: string[] = [];
  try {
    names = readdirSync(triggers)
      .filter((name) => name.endsWith(".json"))
      .sort();
  } catch {}
  for (const name of names) {
    const path = join(triggers, name);
    let value: unknown = null;
    try {
      value = JSON.parse(readFileSync(path, "utf8"));
    } catch {}
    rmSync(path, { force: true });
    if (value !== null && typeof value === "object") trigger(value as Record<string, unknown>);
  }
  realSetTimeout(readTriggers, 5);
};
readTriggers();

try {
  await Effect.runPromise(
    startLocalServerChild({
      environment: child,
      teamStore: teamStore as never,
      host: host as never,
      writeReady: (line) => process.stdout.write(line),
      members,
      marketplace,
      readCommands: (onLine) => {
        if (control) onJsonLines(control, onLine);
      },
      publisher: {
        publish: (machineToken) =>
          Effect.suspend(() => {
            const serverId = teamStore.getIdentity()?.serverId;
            if (!serverId)
              return Effect.fail(
                new RemoteWorkflowError({ cause: new Error("The remote host identity is unavailable.") }),
              );
            centralAuth.useHostCredential(serverId, machineToken);
            signalIngress.reconnect();
            eventsRuntime.setAccountPrincipal();
            eventsRuntime.syncRoutes();
            return host.publishLocalServer();
          }),
        unpublish: () =>
          host.unpublishLocalServer().pipe(
            Effect.ensuring(
              Effect.sync(() => {
                const serverId = teamStore.getIdentity()?.serverId;
                if (serverId) centralAuth.useHostCredential(serverId, null);
                eventsRuntime.setAccountPrincipal();
                signalIngress.reconnect();
              }),
            ),
          ),
      },
      warn: (text, cause) => log({ event: "warn", message: text, error: message(cause) }),
    }),
  );
  reportLocalServerWorkingAgents({
    read: () => working as never,
    subscribe: (listener) => agentEvents.on("event", listener),
    write: (line) => process.stdout.write(line),
  });
} catch (error) {
  log({ event: "error", message: "CodeBot failed to start:", error: failure(error) });
  quit();
}
