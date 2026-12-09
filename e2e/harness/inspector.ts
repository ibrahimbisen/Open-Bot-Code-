import type { Evidence } from "./scenario";

interface InspectorTarget {
  webSocketDebuggerUrl?: string;
}

interface Waiter {
  resolve(value: unknown): void;
  reject(error: Error): void;
}

interface InspectorMessage {
  id?: number;
  method?: string;
  params?: unknown;
  result?: unknown;
  error?: { message?: string };
}

interface EvaluateReply {
  result?: { value?: unknown; description?: string };
  exceptionDetails?: { text?: string; exception?: { description?: string } };
}

type EventHandler = (params: unknown) => void;

export async function waitForJson<T>(url: string, timeoutMs: number, isAlive: () => boolean): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  let lastError = "";
  while (Date.now() < deadline) {
    if (!isAlive()) throw new Error(`The process exited before ${url} answered.`);
    try {
      const response = await fetch(url);
      if (response.ok) return await response.json();
      lastError = `HTTP ${response.status}`;
    } catch (error) {
      lastError = error instanceof Error ? error.message : String(error);
    }
    await new Promise((done) => setTimeout(done, 100));
  }
  throw new Error(`${url} did not answer in ${timeoutMs} ms (${lastError}).`);
}

function isEvaluateReply(value: unknown): value is EvaluateReply {
  return typeof value === "object" && value !== null;
}

export class Inspector {
  private nextId = 1;
  private readonly waiters = new Map<number, Waiter>();
  private readonly handlers = new Map<string, Set<EventHandler>>();

  private constructor(private readonly socket: WebSocket) {
    socket.addEventListener("message", (event) => {
      const message: InspectorMessage = JSON.parse(String(event.data));
      if (message.method) {
        for (const handler of this.handlers.get(message.method) ?? []) handler(message.params);
        return;
      }
      if (message.id === undefined) return;
      const waiter = this.waiters.get(message.id);
      if (!waiter) return;
      this.waiters.delete(message.id);
      if (message.error) waiter.reject(new Error(message.error.message ?? "inspector error"));
      else waiter.resolve(message.result);
    });
    socket.addEventListener("close", () => {
      for (const waiter of this.waiters.values()) waiter.reject(new Error("The inspector connection closed."));
      this.waiters.clear();
    });
  }

  static async connect(port: number, timeoutMs: number, isAlive: () => boolean): Promise<Inspector> {
    const targets = await waitForJson<InspectorTarget[]>(`http://127.0.0.1:${port}/json/list`, timeoutMs, isAlive);
    const url = targets.find((target) => target.webSocketDebuggerUrl)?.webSocketDebuggerUrl;
    if (!url) throw new Error(`The inspector on port ${port} lists no target.`);
    const socket = new WebSocket(url);
    await new Promise<void>((resolve, reject) => {
      socket.addEventListener("open", () => resolve(), { once: true });
      socket.addEventListener("error", () => reject(new Error(`Cannot open ${url}.`)), { once: true });
    });
    return new Inspector(socket);
  }

  on(method: string, handler: EventHandler): () => void {
    const set = this.handlers.get(method) ?? new Set<EventHandler>();
    set.add(handler);
    this.handlers.set(method, set);
    return () => set.delete(handler);
  }

  next(method: string, timeoutMs: number): Promise<unknown> {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        off();
        reject(new Error(`No ${method} event in ${timeoutMs} ms.`));
      }, timeoutMs);
      const off = this.on(method, (params) => {
        clearTimeout(timer);
        off();
        resolve(params);
      });
    });
  }

  send(method: string, params: Evidence = {}): Promise<unknown> {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.waiters.set(id, { resolve, reject });
      this.socket.send(JSON.stringify({ id, method, params }));
    });
  }

  async evaluate(expression: string, awaitPromise = true): Promise<unknown> {
    const reply = await this.send("Runtime.evaluate", {
      expression,
      includeCommandLineAPI: true,
      awaitPromise,
      returnByValue: true,
    });
    if (!isEvaluateReply(reply)) throw new Error("Main-process evaluation gave no reply.");
    if (reply.exceptionDetails) {
      const detail = reply.exceptionDetails.exception?.description ?? reply.exceptionDetails.text ?? "exception";
      throw new Error(`Main-process evaluation failed: ${detail}`);
    }
    return reply.result?.value;
  }

  async runWithStartHook(timeoutMs: number, atStart: () => Promise<void>): Promise<void> {
    await this.send("Debugger.enable");
    const started = new Promise<void>((resolve, reject) => {
      const timer = setTimeout(() => {
        off();
        reject(new Error(`The main process did not reach its first line in ${timeoutMs} ms.`));
      }, timeoutMs);
      const off = this.on("Debugger.paused", () => {
        clearTimeout(timer);
        off();
        let hookError: unknown = null;
        atStart()
          .catch((error: unknown) => {
            hookError = error;
          })
          .then(() => this.send("Debugger.resume"))
          .then(() => this.send("Debugger.disable"))
          .then(() => (hookError === null ? resolve() : reject(hookError)), reject);
      });
    });
    await this.send("Runtime.runIfWaitingForDebugger");
    await started;
  }

  close(): void {
    try {
      this.socket.close();
    } catch {}
  }
}
