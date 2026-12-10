// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records tests/fixtures/relay-routes.json from the REAL TypeScript SignalIngress (src/main/signal-ingress.ts): its
// webhook and GitHub routes against a local mock of the signal service (a `ws` server on 127.0.0.1; no real service
// is called). Each scenario is a list of steps (what the app does, what the service does) and what was seen at each
// step: the `hello` of each socket (its keys in order; the bootstrap ticket shows as <ticket>), the frames the
// ingress sent back, how each socket ended, the readiness of the routes, the state, and what the handlers got (in the
// order they were called). tests/relay_routes.rs runs the same steps against the Rust relay ingress and compares.
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/messaging/tools/record-relay-routes.ts
// The TypeScript ingress waits its real delays (a retry is 1 to 2 s), so a run takes about half a minute.
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
import { type WebSocket, WebSocketServer } from "ws";
import { SignalIngress } from "../../../src/main/signal-ingress";

type Json = any;

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const WAIT_MS = 10_000;
const SIG = (digit: string) => `sha256=${digit.repeat(64)}`;
const b64 = (text: string) => Buffer.from(text).toString("base64");

function webhook(requestId: string, deliveryId: string, body: string, extra: Json = {}): Json {
  return {
    type: "webhook-delivery",
    version: 1,
    requestId,
    routeId: "route-1",
    timestamp: "1700000000",
    deliveryId,
    signature: SIG("a"),
    bodyBase64: b64(body),
    ...extra,
  };
}

function github(requestId: string, event: string, deliveryId: string, body: string): Json {
  return { type: "github-delivery", version: 1, requestId, event, deliveryId, bodyBase64: b64(body) };
}

const READY = {
  type: "ready",
  version: 1,
  connectionId: null,
  resumeToken: "r",
  iceServers: [],
  capabilities: [],
};
const WEBHOOK_READY = { type: "webhook-ready", version: 1 };
const GITHUB_READY = { type: "github-ready", version: 1 };
const STANDARD = { signature: "v1,c2lnbmF0dXJl", format: "standard-webhooks" };

/** The scenarios. Answers: `{status}`, `{fail: true}` (the handler fails), `{status, wait: gate}` (after `open`). */
const scenarios: Array<{ name: string; steps: Json[] }> = [
  {
    name: "webhook deliveries reach the handler and its status goes back",
    steps: [
      { app: "webhookAnswers", answers: [{ status: 202 }, { status: 401 }, { fail: true }] },
      { app: "acquire", route: "webhooks", hold: "w" },
      { server: "awaitSocket" },
      { app: "readiness" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { app: "readiness" },
      { server: "send", frame: WEBHOOK_READY },
      { app: "awaitReadiness", webhookReady: true, githubReady: false },
      { server: "send", frame: webhook("q1", "d-1", '{"a":1}') },
      { server: "awaitFrame" },
      { app: "handled", count: 1 },
      { server: "send", frame: webhook("q2", "msg_2", "payload", STANDARD) },
      { server: "awaitFrame" },
      { server: "send", frame: webhook("q3", "d-3", "") },
      { server: "awaitFrame" },
      { app: "handled", count: 2 },
      { app: "webhooksOff" },
      { server: "send", frame: webhook("q4", "d-4", "{}") },
      { server: "awaitFrame" },
      { app: "handled", count: 0 },
      { app: "release", hold: "w" },
      { server: "awaitEnd" },
      { app: "readiness" },
      { server: "quiet", ms: 300 },
    ],
  },
  {
    name: "github deliveries, and the time without them once the route is back",
    steps: [
      { app: "githubAnswers", answers: [{ status: 202 }, { fail: true }] },
      { app: "acquire", route: "github", hold: "g" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { server: "send", frame: GITHUB_READY },
      { app: "awaitReadiness", webhookReady: false, githubReady: true },
      { server: "send", frame: github("q1", "push", "d-1", '{"ref":"main"}') },
      { server: "awaitFrame" },
      { app: "handled", count: 1 },
      { server: "send", frame: github("q2", "issues", "d-2", "{}") },
      { server: "awaitFrame" },
      { app: "handled", count: 1 },
      { server: "close", code: 1012 },
      { server: "awaitEnd" },
      { app: "awaitState", state: "unavailable" },
      { app: "readiness" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { app: "handled", count: 0 },
      { server: "send", frame: GITHUB_READY },
      { app: "awaitReadiness", webhookReady: false, githubReady: true },
      { app: "handled", count: 1 },
      { app: "githubOff" },
      { server: "send", frame: github("q3", "push", "d-3", "{}") },
      { server: "awaitFrame" },
      { app: "release", hold: "g" },
      { server: "awaitEnd" },
      { server: "quiet", ms: 300 },
    ],
  },
  {
    name: "each new route opens the one socket again with its ticket",
    steps: [
      { app: "acquire", route: "slack", hold: "s" },
      { app: "acquire", route: "discord", hold: "d" },
      { app: "acquire", route: "telegram", hold: "t" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { app: "acquire", route: "webhooks", hold: "w" },
      { app: "readiness" },
      { server: "awaitEnd" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { server: "send", frame: WEBHOOK_READY },
      { app: "awaitReadiness", webhookReady: true, githubReady: false },
      { app: "acquire", route: "github", hold: "g" },
      { app: "readiness" },
      { server: "awaitEnd" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { app: "acquire", route: "webhooks", hold: "w2" },
      { app: "acquire", route: "github", hold: "g2" },
      { server: "silent", ms: 300 },
      { app: "release", hold: "w" },
      { app: "release", hold: "w2" },
      { app: "release", hold: "g" },
      { app: "release", hold: "s" },
      { app: "release", hold: "d" },
      { app: "release", hold: "t" },
      { server: "silent", ms: 300 },
      { app: "release", hold: "g2" },
      { server: "awaitEnd" },
      { server: "quiet", ms: 300 },
    ],
  },
  {
    name: "a missing webhook or GitHub ticket leaves its route out and is asked for again",
    steps: [
      { app: "tickets", webhook: "fail" },
      { app: "acquire", route: "slack", hold: "s" },
      { app: "acquire", route: "webhooks", hold: "w" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { app: "tickets", webhook: "ok" },
      { server: "awaitEnd" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { server: "send", frame: WEBHOOK_READY },
      { app: "awaitReadiness", webhookReady: true, githubReady: false },
      { app: "tickets", github: "fail" },
      { app: "acquire", route: "github", hold: "g" },
      { server: "awaitEnd" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { app: "tickets", github: "ok" },
      { server: "awaitEnd" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { server: "silent", ms: 300 },
      { app: "release", hold: "s" },
      { app: "release", hold: "w" },
      { app: "release", hold: "g" },
      { server: "awaitEnd" },
    ],
  },
  {
    name: "a missing ticket of the only route is a failed open that waits and tries again",
    steps: [
      { app: "tickets", github: "fail" },
      { app: "acquire", route: "github", hold: "g" },
      { server: "quiet", ms: 500 },
      { app: "awaitState", state: "unavailable" },
      { app: "tickets", github: "ok" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { app: "release", hold: "g" },
      { server: "awaitEnd" },
    ],
  },
  {
    name: "deliveries reach the handlers in the order they came, and wait for them apart",
    steps: [
      { app: "webhookAnswers", answers: [{ status: 202, wait: "first" }, { status: 200 }] },
      { app: "githubAnswers", answers: [{ status: 202 }] },
      { app: "acquire", route: "webhooks", hold: "w" },
      { app: "acquire", route: "github", hold: "g" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { server: "send", frame: webhook("q1", "d-1", "first") },
      { server: "send", frame: webhook("q2", "d-2", "second") },
      { server: "send", frame: github("q3", "push", "d-3", "third") },
      { server: "awaitFrames", count: 2 },
      { server: "silent", ms: 200 },
      { app: "open", gate: "first" },
      { server: "awaitFrame" },
      { app: "handled", count: 3 },
      { app: "release", hold: "w" },
      { app: "release", hold: "g" },
      { server: "awaitEnd" },
    ],
  },
  {
    name: "a broken webhook or GitHub frame closes the socket",
    steps: [
      { app: "webhookAnswers", answers: [] },
      { app: "acquire", route: "webhooks", hold: "w" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { server: "send", frame: webhook("q1", "d-1", "{}", { signature: "v1,abc" }) },
      { server: "awaitEnd" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { server: "send", frame: webhook("q2", "d-2", "{}", { ...STANDARD, format: "other" }) },
      { server: "awaitEnd" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { server: "send", frame: github("q3", "not an event", "d-3", "{}") },
      { server: "awaitEnd" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { app: "handled", count: 0 },
      { app: "release", hold: "w" },
      { server: "awaitEnd" },
    ],
  },
  {
    name: "letting go of GitHub forgets the time it was down",
    steps: [
      { app: "githubAnswers", answers: [] },
      { app: "acquire", route: "webhooks", hold: "w" },
      { app: "acquire", route: "github", hold: "g" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { server: "send", frame: GITHUB_READY },
      { app: "awaitReadiness", webhookReady: false, githubReady: true },
      { server: "close", code: 1012 },
      { server: "awaitEnd" },
      { app: "awaitState", state: "unavailable" },
      { app: "readiness" },
      { app: "release", hold: "g" },
      { app: "acquire", route: "github", hold: "g2" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { server: "send", frame: GITHUB_READY },
      { app: "awaitReadiness", webhookReady: false, githubReady: true },
      { server: "silent", ms: 300 },
      { app: "handled", count: 0 },
      { app: "release", hold: "w" },
      { app: "release", hold: "g2" },
      { server: "awaitEnd" },
    ],
  },
  {
    name: "a reconnect takes the readiness away at once",
    steps: [
      { app: "acquire", route: "webhooks", hold: "w" },
      { app: "acquire", route: "github", hold: "g" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { server: "send", frame: WEBHOOK_READY },
      { server: "send", frame: GITHUB_READY },
      { app: "awaitReadiness", webhookReady: true, githubReady: true },
      { app: "reconnect" },
      { app: "readiness" },
      { server: "awaitEnd" },
      { server: "awaitSocket" },
      { server: "send", frame: READY },
      { app: "awaitState", state: "online" },
      { app: "readiness" },
      { server: "send", frame: WEBHOOK_READY },
      { app: "awaitReadiness", webhookReady: true, githubReady: false },
      { app: "release", hold: "w" },
      { app: "release", hold: "g" },
      { server: "awaitEnd" },
    ],
  },
];

// ---------------------------------------------------------------------------------------------------------------------

class Peer {
  readonly frames: string[] = [];
  readonly #waiters: Array<() => void> = [];
  end: number | null | undefined = undefined;

  constructor(readonly socket: WebSocket) {
    socket.on("message", (data, isBinary) => {
      if (!isBinary) this.frames.push(data.toString());
      this.#wake();
    });
    socket.on("close", (code) => {
      this.end = code === 1005 || code === 1006 ? null : code;
      this.#wake();
    });
  }

  #wake() {
    for (const waiter of this.#waiters.splice(0)) waiter();
  }

  changed(ms: number): Promise<boolean> {
    return new Promise((resolve) => {
      const timer = setTimeout(() => resolve(false), ms);
      this.#waiters.push(() => {
        clearTimeout(timer);
        resolve(true);
      });
    });
  }
}

async function until<T>(read: () => T | undefined, wait: (ms: number) => Promise<unknown>, what: string): Promise<T> {
  const deadline = Date.now() + WAIT_MS;
  for (;;) {
    const value = read();
    if (value !== undefined) return value;
    const left = deadline - Date.now();
    if (left <= 0) throw new Error(`timed out waiting for ${what}`);
    await wait(Math.min(left, 50));
  }
}

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** The hello as sent, its keys in order; the bootstrap ticket changes with each open, so it shows as <ticket>. */
function normalHello(text: string): string {
  const hello = JSON.parse(text);
  if (typeof hello.token === "string") hello.token = "<ticket>";
  return JSON.stringify(hello);
}

async function run(scenario: { name: string; steps: Json[] }): Promise<Json[]> {
  const server = new WebSocketServer({ host: "127.0.0.1", port: 0 });
  await new Promise<void>((resolve) => server.once("listening", () => resolve()));
  const port = (server.address() as Json).port;
  const peers: Peer[] = [];
  let taken = 0;
  let current: Peer | null = null;
  server.on("connection", (socket) => peers.push(new Peer(socket)));

  const tickets = { webhook: "ok", github: "ok" } as Record<string, string>;
  let issued = 0;
  const later = <A>(value: () => A) => Effect.promise(() => sleep(1).then(value));
  const refused = () =>
    Effect.flatMap(
      later(() => null),
      () => Effect.fail(new Error("not now") as Json),
    );
  const ingress = new SignalIngress({
    hostId: () => "h1",
    signedIn: () => true,
    issueTicket: () => later(() => ({ ticket: `ticket-${++issued}`, signalUrl: `ws://127.0.0.1:${port}/v1/signal` })),
    issueSlackRoute: () => later(() => ({ ticket: "slack-ticket", ids: null })),
    issueDiscordRoute: () => later(() => "discord-ticket"),
    issueTelegramRoute: () => later(() => ({ ticket: "telegram-ticket", ids: null })),
    issueWebhookRoute: () => (tickets.webhook === "ok" ? later(() => "webhook-ticket") : refused()) as Json,
    issueGitHubRoute: () => (tickets.github === "ok" ? later(() => "github-ticket") : refused()) as Json,
  });

  const handled: Json[] = [];
  let seen = 0;
  const gates = new Map<string, { open: boolean; waiters: Array<() => void> }>();
  const gate = (name: string) => {
    let known = gates.get(name);
    if (!known) {
      known = { open: false, waiters: [] };
      gates.set(name, known);
    }
    return known;
  };
  const answerWith = (answers: Json[]) => () => {
    const answer = answers.shift() ?? { status: 200 };
    return Effect.promise(async () => {
      if (answer.wait) {
        const waiting = gate(answer.wait);
        if (!waiting.open) await new Promise<void>((resolve) => waiting.waiters.push(resolve));
      }
      return answer;
    }).pipe(
      Effect.flatMap((answer: Json) =>
        answer.fail ? Effect.fail(new Error("failed")) : Effect.succeed({ status: answer.status }),
      ),
    );
  };
  const text = (body: Uint8Array) => Buffer.from(body).toString("utf8");
  const holds = new Map<string, () => void>();
  const log: Json[] = [];

  const peer = () => {
    if (!current) throw new Error("no socket");
    return current;
  };
  const readiness = () => ({ webhookReady: ingress.webhookReady(), githubReady: ingress.githubReady() });

  for (const step of scenario.steps) {
    let seenNow: Json;
    if (step.app === "webhookAnswers") {
      const answer = answerWith([...step.answers]);
      ingress.handleWebhooks((delivery: Json) => {
        handled.push({
          webhook: {
            routeId: delivery.routeId,
            deliveryId: delivery.deliveryId,
            timestamp: delivery.timestamp,
            signature: delivery.signature,
            body: text(delivery.body),
            ...("format" in delivery ? { format: delivery.format } : {}),
          },
        });
        return answer() as Json;
      });
    } else if (step.app === "webhooksOff") ingress.handleWebhooks(null);
    else if (step.app === "githubAnswers") {
      const answer = answerWith([...step.answers]);
      ingress.handleGitHub({
        deliver: (delivery: Json) => {
          handled.push({
            github: {
              event: delivery.event,
              deliveryId: delivery.deliveryId,
              body: text(delivery.body),
            },
          });
          return answer() as Json;
        },
        offline: (from: number, to: number) =>
          Effect.sync(() => {
            handled.push({ offline: { ordered: from > 0 && from <= to } });
          }),
      });
    } else if (step.app === "githubOff") ingress.handleGitHub(null);
    else if (step.app === "acquire") {
      const route = step.route;
      holds.set(
        step.hold,
        route === "webhooks"
          ? ingress.acquireWebhooks()
          : route === "github"
            ? ingress.acquireGitHub()
            : ingress.acquire(route),
      );
    } else if (step.app === "release") {
      holds.get(step.hold)?.();
      holds.delete(step.hold);
    } else if (step.app === "reconnect") ingress.reconnect();
    else if (step.app === "tickets") {
      if (step.webhook) tickets.webhook = step.webhook;
      if (step.github) tickets.github = step.github;
    } else if (step.app === "open") {
      const waiting = gate(step.gate);
      waiting.open = true;
      for (const resolve of waiting.waiters.splice(0)) resolve();
    } else if (step.app === "readiness") seenNow = readiness();
    else if (step.app === "awaitReadiness") {
      seenNow = await until(
        () => {
          const now = readiness();
          return now.webhookReady === step.webhookReady && now.githubReady === step.githubReady ? now : undefined;
        },
        sleep,
        "the readiness",
      );
    } else if (step.app === "awaitState") {
      seenNow = {
        state: await until(() => (ingress.state() === step.state ? step.state : undefined), sleep, step.state),
      };
    } else if (step.app === "handled") {
      if (step.count === 0) await sleep(100);
      await until(() => (handled.length - seen >= step.count ? true : undefined), sleep, "the handlers");
      seenNow = handled.slice(seen, seen + step.count);
      seen += step.count;
      if (handled.length > seen) throw new Error(`more handler calls than ${step.count}: ${JSON.stringify(handled)}`);
    } else if (step.server === "awaitSocket") {
      current = await until(() => (peers.length > taken ? peers[taken] : undefined), sleep, "a socket");
      taken += 1;
      const hello = await until(
        () => current?.frames.shift(),
        (ms) => peer().changed(ms),
        "the hello",
      );
      seenNow = { hello: normalHello(hello) };
    } else if (step.server === "send") peer().socket.send(JSON.stringify(step.frame));
    else if (step.server === "awaitFrame") {
      seenNow = JSON.parse(
        await until(
          () => peer().frames.shift(),
          (ms) => peer().changed(ms),
          "a frame",
        ),
      );
    } else if (step.server === "awaitFrames") {
      const frames: Json[] = [];
      while (frames.length < step.count)
        frames.push(
          JSON.parse(
            await until(
              () => peer().frames.shift(),
              (ms) => peer().changed(ms),
              "a frame",
            ),
          ),
        );
      seenNow = frames.sort((a, b) => String(a.requestId).localeCompare(String(b.requestId)));
    } else if (step.server === "awaitEnd") {
      const end = await until(
        () => (peer().end !== undefined ? { end: peer().end } : undefined),
        (ms) => peer().changed(ms),
        "the end",
      );
      if (peer().frames.length) throw new Error(`frames before the end: ${peer().frames.join(" ")}`);
      seenNow = end;
    } else if (step.server === "close") peer().socket.close(step.code);
    else if (step.server === "quiet") {
      await sleep(step.ms);
      seenNow = { quiet: peers.length === taken };
    } else if (step.server === "silent") {
      await sleep(step.ms);
      seenNow = { silent: peer().frames.length === 0 && peer().end === undefined };
    } else throw new Error(`unknown step ${JSON.stringify(step)}`);
    log.push(seenNow === undefined ? { step } : { step, seen: seenNow });
  }
  await Effect.runPromise(ingress.dispose());
  for (const peer of peers) peer.socket.terminate();
  await new Promise<void>((resolve) => server.close(() => resolve()));
  return log;
}

const results: Json[] = [];
for (const scenario of scenarios) {
  const started = Date.now();
  results.push({ name: scenario.name, steps: await run(scenario) });
  console.log(`${scenario.name}: ${Date.now() - started} ms`);
}
writeFileSync(join(out, "relay-routes.json"), `${JSON.stringify({ scenarios: results }, null, 1)}\n`);
console.log(`wrote ${results.length} scenarios`);
process.exit(0);
