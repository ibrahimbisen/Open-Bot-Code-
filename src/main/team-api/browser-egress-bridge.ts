import { connect, type Socket } from "node:net";
import { RelayAddressRefused, type RelayExit } from "../../backend/browser-profiles/browser-proxy-relay";
import { BrowserEgressRefusedError } from "../browser-egress-mux";
import type { BrowserEgressRefusal, BrowserHostEvent } from "../rust-bridge/browser";

/**
 * The Rust browser host (crates/browser `computer.rs`, `BridgeLink`) asks the team side for one stream to a member's
 * computer per connection of a profile whose proxy is that computer. This is the team side: it opens the stream on the
 * member's egress mux (`BrowserEgressHost.exit`), connects to the host's loopback bridge, sends `<token> <requestId>\n`
 * and then pipes the bytes both ways. When the stream does not open it calls `egressRefuse` with the reason, so the
 * browser's connection fails at once instead of after the host's 30 s limit.
 */
export type BrowserEgressOpen = Extract<BrowserHostEvent, { kind: "egress.open" }>;

/** The host side of the bridge: `RustBrowserHost` has both. */
export interface BrowserEgressBridgeHost {
  onEvent(listener: (event: BrowserHostEvent) => void): void;
  egressRefuse(requestId: string, reason: BrowserEgressRefusal): Promise<unknown>;
}

export interface BrowserEgressBridgeOptions {
  /** `BrowserEgressHost.exit`: opens a stream on the member's computer. */
  exit(memberId: string): RelayExit;
  refuse(requestId: string, reason: BrowserEgressRefusal): Promise<unknown>;
  /** Time to open the stream on the member's computer (the host waits 30 s for the whole answer). */
  openTimeoutMs?: number;
  /** Time to connect to the bridge of the host. */
  connectTimeoutMs?: number;
}

const OPEN_TIMEOUT_MS = 25_000;
const CONNECT_TIMEOUT_MS = 3_000;

/** The port of a `127.0.0.1:<port>` bridge address; `null` for anything else (the bridge never leaves this computer). */
export function bridgePort(address: string): number | null {
  const match = /^127\.0\.0\.1:(\d{1,5})$/.exec(address);
  const port = match ? Number(match[1]) : Number.NaN;
  return Number.isInteger(port) && port >= 1 && port <= 65_535 ? port : null;
}

/** The refusal the host gets for an open that failed. */
export function egressRefusalOf(error: unknown): BrowserEgressRefusal {
  if (error instanceof BrowserEgressRefusedError) return error.reason;
  if (error instanceof RelayAddressRefused) return "address";
  return "connect";
}

export class BrowserEgressBridge {
  readonly #options: BrowserEgressBridgeOptions;
  readonly #opening = new Set<AbortController>();
  readonly #links = new Set<{ destroy(): void }>();
  #closed = false;

  constructor(options: BrowserEgressBridgeOptions) {
    this.#options = options;
  }

  /** How many streams are piped to the host now. */
  get links(): number {
    return this.#links.size;
  }

  /** One `egress.open` event. Resolves when the bytes flow or the host has the refusal. */
  async handle(event: BrowserEgressOpen): Promise<void> {
    const port = bridgePort(event.bridge);
    if (this.#closed) return this.#refuse(event.requestId, "closed");
    if (port === null) return this.#refuse(event.requestId, "connect");
    const attempt = new AbortController();
    this.#opening.add(attempt);
    const timer = setTimeout(() => attempt.abort(), this.#options.openTimeoutMs ?? OPEN_TIMEOUT_MS);
    let opened: Awaited<ReturnType<RelayExit>>;
    try {
      opened = await this.#options.exit(event.memberId)({ host: event.host, port: event.port }, attempt.signal);
    } catch (error) {
      return this.#refuse(
        event.requestId,
        attempt.signal.aborted && !this.#closed ? "connect" : egressRefusalOf(error),
      );
    } finally {
      clearTimeout(timer);
      this.#opening.delete(attempt);
    }
    const { stream, early } = opened;
    if (this.#closed) {
      stream.destroy();
      return this.#refuse(event.requestId, "closed");
    }
    let socket: Socket;
    try {
      socket = await this.#connect(port);
    } catch {
      stream.destroy();
      return this.#refuse(event.requestId, "connect");
    }
    if (this.#closed) {
      socket.destroy();
      stream.destroy();
      return;
    }
    const link = {
      destroy: () => {
        socket.destroy();
        stream.destroy();
      },
    };
    this.#links.add(link);
    const end = () => {
      if (!this.#links.delete(link)) return;
      link.destroy();
    };
    socket.once("close", end);
    stream.once("close", end);
    socket.on("error", end);
    stream.on("error", end);
    socket.write(`${event.token} ${event.requestId}\n`);
    if (early.length > 0) socket.write(early);
    stream.pipe(socket);
    socket.pipe(stream);
  }

  /** Stops opening and ends every piped stream. */
  close(): void {
    this.#closed = true;
    for (const attempt of this.#opening) attempt.abort();
    this.#opening.clear();
    for (const link of [...this.#links]) link.destroy();
    this.#links.clear();
  }

  #connect(port: number): Promise<Socket> {
    return new Promise<Socket>((resolve, reject) => {
      const socket = connect({ host: "127.0.0.1", port });
      const fail = () => {
        clearTimeout(timer);
        socket.destroy();
        reject(new Error("The browser bridge did not take the connection."));
      };
      const timer = setTimeout(fail, this.#options.connectTimeoutMs ?? CONNECT_TIMEOUT_MS);
      socket.once("error", fail);
      socket.once("connect", () => {
        clearTimeout(timer);
        socket.off("error", fail);
        socket.setNoDelay(true);
        resolve(socket);
      });
    });
  }

  #refuse(requestId: string, reason: BrowserEgressRefusal): Promise<void> {
    return this.#options.refuse(requestId, reason).then(
      () => undefined,
      () => undefined,
    );
  }
}

/**
 * Serve the `egress.open` events of a Rust browser host with the member streams of `exit` (the app passes
 * `(memberId) => browserEgress.exit(memberId)`, the same exit the TypeScript browser uses as `computerExit`).
 */
export function attachBrowserEgressBridge(
  host: BrowserEgressBridgeHost,
  exit: (memberId: string) => RelayExit,
  options: Pick<BrowserEgressBridgeOptions, "openTimeoutMs" | "connectTimeoutMs"> = {},
): BrowserEgressBridge {
  const bridge = new BrowserEgressBridge({
    ...options,
    exit,
    refuse: (requestId, reason) => host.egressRefuse(requestId, reason),
  });
  host.onEvent((event) => {
    if (event.kind === "egress.open") void bridge.handle(event);
  });
  return bridge;
}
