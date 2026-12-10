import { randomUUID } from "node:crypto";
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";

export interface PageHello {
  href: string;
  visibility: string;
  focus: boolean;
  hasCodebot: boolean;
  at: number;
}

interface Step {
  id: string;
  source: string;
  arg: string;
}

interface StepReply {
  id: string;
  ok: boolean;
  value?: string;
  error?: string;
  errors?: string[];
}

interface Waiting {
  resolve(reply: StepReply): void;
  timer: NodeJS.Timeout;
}

const POLL_MS = 15_000;
const BODY_LIMIT = 8 * 1024 * 1024;

function readBody(request: IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    let size = 0;
    request.on("data", (chunk: Buffer) => {
      size += chunk.length;
      if (size > BODY_LIMIT) {
        reject(new Error("Step body too large."));
        request.destroy();
        return;
      }
      chunks.push(chunk);
    });
    request.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    request.on("error", reject);
  });
}

interface ReplyJson {
  id?: string;
  ok?: boolean;
  value?: string;
  error?: string;
  errors?: string[];
}

interface HelloJson {
  href?: string;
  visibility?: string;
  focus?: boolean;
  hasCodebot?: boolean;
}

function stepReply(text: string): StepReply | null {
  const parsed: ReplyJson | null = JSON.parse(text);
  if (typeof parsed !== "object" || parsed === null || typeof parsed.id !== "string") return null;
  return {
    id: parsed.id,
    ok: parsed.ok === true,
    ...(typeof parsed.value === "string" ? { value: parsed.value } : {}),
    ...(typeof parsed.error === "string" ? { error: parsed.error } : {}),
    ...(Array.isArray(parsed.errors) ? { errors: parsed.errors.map(String) } : {}),
  };
}

function pageHello(text: string): PageHello | null {
  const parsed: HelloJson | null = JSON.parse(text);
  if (typeof parsed !== "object" || parsed === null) return null;
  return {
    href: String(parsed.href ?? ""),
    visibility: String(parsed.visibility ?? ""),
    focus: parsed.focus === true,
    hasCodebot: parsed.hasCodebot === true,
    at: Date.now(),
  };
}

export class StepServer {
  readonly token = randomUUID();
  readonly pageErrors: string[] = [];
  hello: PageHello | null = null;
  polls = 0;
  private readonly queue: Step[] = [];
  private readonly pending = new Map<string, Waiting>();
  private poller: { response: ServerResponse; timer: NodeJS.Timeout } | null = null;
  private helloWaiters: Array<(hello: PageHello) => void> = [];
  private stopped = false;

  private constructor(private readonly server: Server) {}

  static async start(): Promise<StepServer> {
    let instance: StepServer | null = null;
    const server = createServer((request, response) => {
      if (instance) instance.handle(request, response);
      else response.writeHead(503).end();
    });
    await new Promise<void>((resolve, reject) => {
      server.once("error", reject);
      server.listen(0, "127.0.0.1", () => resolve());
    });
    instance = new StepServer(server);
    return instance;
  }

  get origin(): string {
    const address = this.server.address();
    if (address === null || typeof address === "string") throw new Error("The step server has no port.");
    return `http://127.0.0.1:${address.port}`;
  }

  waitForHello(timeoutMs: number): Promise<PageHello | null> {
    if (this.hello) return Promise.resolve(this.hello);
    return new Promise((resolve) => {
      const timer = setTimeout(() => resolve(null), timeoutMs);
      this.helloWaiters.push((hello) => {
        clearTimeout(timer);
        resolve(hello);
      });
    });
  }

  run<R>(source: string, arg: unknown, timeoutMs: number): Promise<R> {
    if (this.stopped) return Promise.reject(new Error("The page driver has stopped."));
    const step: Step = { id: randomUUID(), source, arg: JSON.stringify(arg === undefined ? null : arg) };
    return new Promise<R>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(step.id);
        reject(new Error(`The page did not answer a step in ${timeoutMs} ms.`));
      }, timeoutMs);
      this.pending.set(step.id, {
        timer,
        resolve: (reply) => {
          clearTimeout(timer);
          this.pending.delete(step.id);
          if (reply.errors) this.pageErrors.push(...reply.errors);
          if (!reply.ok) {
            reject(new Error(reply.error ?? "The page step failed."));
            return;
          }
          const value: R = JSON.parse(reply.value ?? "null");
          resolve(value);
        },
      });
      this.queue.push(step);
      this.flush();
    });
  }

  async stop(): Promise<void> {
    this.stopped = true;
    if (this.poller) {
      clearTimeout(this.poller.timer);
      this.send(this.poller.response, 200, JSON.stringify({ stop: true }));
      this.poller = null;
    }
    for (const [id, waiting] of this.pending) {
      clearTimeout(waiting.timer);
      waiting.resolve({ id, ok: false, error: "The page driver has stopped." });
    }
    this.pending.clear();
    await new Promise<void>((resolve) => this.server.close(() => resolve()));
  }

  private send(response: ServerResponse, status: number, body = ""): void {
    response.writeHead(status, {
      "access-control-allow-origin": "*",
      "access-control-allow-headers": "content-type, x-e2e-token",
      "access-control-allow-methods": "GET, POST, OPTIONS",
      "cache-control": "no-store",
      "content-type": "application/json",
    });
    response.end(body);
  }

  private flush(): void {
    const poller = this.poller;
    const step = this.queue[0];
    if (!poller || !step) return;
    this.queue.shift();
    this.poller = null;
    clearTimeout(poller.timer);
    this.send(poller.response, 200, JSON.stringify(step));
  }

  private handle(request: IncomingMessage, response: ServerResponse): void {
    if (request.method === "OPTIONS") {
      this.send(response, 204);
      return;
    }
    if (request.headers["x-e2e-token"] !== this.token) {
      this.send(response, 403);
      return;
    }
    const path = (request.url ?? "").split("?")[0];
    if (request.method === "GET" && path === "/next") {
      this.polls += 1;
      if (this.stopped) {
        this.send(response, 200, JSON.stringify({ stop: true }));
        return;
      }
      if (this.poller) {
        clearTimeout(this.poller.timer);
        this.send(this.poller.response, 204);
      }
      const timer = setTimeout(() => {
        if (this.poller?.response !== response) return;
        this.poller = null;
        this.send(response, 204);
      }, POLL_MS);
      this.poller = { response, timer };
      response.on("close", () => {
        if (this.poller?.response === response) {
          clearTimeout(timer);
          this.poller = null;
        }
      });
      this.flush();
      return;
    }
    if (request.method === "POST" && (path === "/result" || path === "/hello")) {
      readBody(request)
        .then((text) => {
          if (path === "/hello") {
            const hello = pageHello(text);
            if (hello) {
              this.hello = hello;
              for (const waiter of this.helloWaiters.splice(0)) waiter(hello);
            }
          } else {
            const reply = stepReply(text);
            if (reply) this.pending.get(reply.id)?.resolve(reply);
          }
          this.send(response, 204);
        })
        .catch(() => this.send(response, 400));
      return;
    }
    this.send(response, 404);
  }
}

export class TauriPage {
  constructor(
    private readonly server: StepServer,
    private readonly timeoutMs = 300_000,
  ) {}

  evaluate<R, A>(fn: (arg: A) => R | Promise<R>, arg: A): Promise<R> {
    return this.server.run<R>(fn.toString(), arg, this.timeoutMs);
  }
}
