import { createServer, request as httpRequest } from "node:http";
import { connect } from "node:net";
import { listen, type MockServer } from "./http";

export interface EgressAttempt {
  method: string;
  target: string;
  host: string;
  allowed: boolean;
  at: string;
}

export interface EgressProxy extends MockServer {
  attempts: EgressAttempt[];
  blockedHosts(): string[];
}

const LOOPBACK = new Set(["127.0.0.1", "localhost", "::1", "[::1]"]);

function hostOf(target: string): { host: string; port: number } {
  const match = /^\[?([^\]]+?)\]?:(\d+)$/u.exec(target);
  if (match?.[1] && match[2]) return { host: match[1], port: Number(match[2]) };
  return { host: target, port: 443 };
}

export async function startEgressProxy(): Promise<EgressProxy> {
  const attempts: EgressAttempt[] = [];
  const record = (method: string, target: string, host: string): boolean => {
    const allowed = LOOPBACK.has(host);
    attempts.push({ method, target, host, allowed, at: new Date().toISOString() });
    return allowed;
  };
  const server = createServer((request, response) => {
    const target = request.url ?? "";
    let url: URL;
    try {
      url = new URL(target);
    } catch {
      response.writeHead(400).end();
      return;
    }
    if (!record(request.method ?? "GET", target, url.hostname)) {
      response.writeHead(403, { "content-type": "text/plain" }).end("e2e egress proxy: external host refused");
      return;
    }
    const forward = httpRequest(
      {
        host: url.hostname,
        port: url.port,
        path: `${url.pathname}${url.search}`,
        method: request.method,
        headers: request.headers,
      },
      (upstream) => {
        response.writeHead(upstream.statusCode ?? 502, upstream.headers);
        upstream.pipe(response);
      },
    );
    forward.on("error", () => response.writeHead(502).end());
    request.pipe(forward);
  });
  server.on("connect", (request, socket, head) => {
    const target = request.url ?? "";
    const { host, port } = hostOf(target);
    if (!record("CONNECT", target, host)) {
      socket.end("HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n");
      return;
    }
    const upstream = connect(port, host, () => {
      socket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
      upstream.write(head);
      upstream.pipe(socket);
      socket.pipe(upstream);
    });
    upstream.on("error", () => socket.destroy());
    socket.on("error", () => upstream.destroy());
  });
  const mock = await listen(server);
  return {
    ...mock,
    attempts,
    blockedHosts: () =>
      [...new Set(attempts.filter((attempt) => !attempt.allowed).map((attempt) => attempt.host))].sort(),
  };
}
