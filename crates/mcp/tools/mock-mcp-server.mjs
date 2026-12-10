// AGENT-ATTN: a local MCP server for the probe recordings (`record-probe.ts`) and their Rust replay
// (`crates/mcp/tests/probe_replay.rs`). No network beyond 127.0.0.1, no dependencies.
//
//   node mock-mcp-server.mjs stdio <mode>   one MCP server on stdin/stdout
//   node mock-mcp-server.mjs http           web MCP servers on 127.0.0.1; prints "PORT <n>", then serves until killed
import { createServer } from "node:http";
import { createInterface } from "node:readline";

const tool = (name) => ({ name, description: `Tool ${name}`, inputSchema: { type: "object", properties: {} } });

function answer(mode, message) {
  const { id, method, params } = message;
  if (id === undefined) return null;
  if (method === "initialize") {
    return {
      jsonrpc: "2.0",
      id,
      result: {
        protocolVersion: params?.protocolVersion ?? "2025-06-18",
        capabilities: { tools: {} },
        serverInfo: { name: "mock", version: "1.0.0" },
      },
    };
  }
  if (method === "tools/list") {
    if (mode === "pages") {
      const cursor = params?.cursor;
      const page = cursor === undefined ? ["a1", "a2"] : cursor === "b" ? ["c1"] : ["b1", "b2"];
      const nextCursor = cursor === undefined ? "b" : cursor === "b" ? "b" : undefined;
      return { jsonrpc: "2.0", id, result: { tools: page.map(tool), ...(nextCursor ? { nextCursor } : {}) } };
    }
    if (mode === "many") {
      const tools = Array.from({ length: 60 }, (_, index) => tool(`${"n".repeat(140)}é${index}`));
      return { jsonrpc: "2.0", id, result: { tools } };
    }
    if (mode === "list-error") return { jsonrpc: "2.0", id, error: { code: -32603, message: "listing failed" } };
    return { jsonrpc: "2.0", id, result: { tools: ["alpha", "beta", "gamma", "délta"].map(tool) } };
  }
  if (method === "tools/call") {
    if (params?.name === "fail") return { jsonrpc: "2.0", id, error: { code: -32602, message: "bad arguments" } };
    return {
      jsonrpc: "2.0",
      id,
      result: { content: [{ type: "text", text: `called ${params?.name} with ${JSON.stringify(params?.arguments)}` }] },
    };
  }
  return { jsonrpc: "2.0", id, error: { code: -32601, message: `Method not found: ${method}` } };
}

function stdio(mode) {
  if (mode === "exit") {
    process.stderr.write("starting mock\nfatal: the token secret-token-123 was refused\n");
    process.exit(3);
  }
  if (mode === "npm-fail") {
    process.stderr.write("npm error code ECONNRESET\nnpm error network aborted\n");
    process.exit(1);
  }
  if (mode === "long-exit") {
    process.stderr.write(`${"x".repeat(5000)}\n${"é".repeat(3000)}\nlast line\n`);
    process.exit(1);
  }
  if (mode === "quiet-exit") process.exit(0);
  const lines = createInterface({ input: process.stdin });
  if (mode === "bad-line") process.stdout.write("this is not json\n");
  lines.on("line", (line) => {
    if (mode === "silent") return;
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    if (mode === "exit-after-init" && message.method === "tools/list") {
      process.stderr.write("crashed while listing\n");
      process.exit(2);
    }
    const reply = answer(mode, message);
    if (reply) process.stdout.write(`${JSON.stringify(reply)}\n`);
  });
}

function readBody(request) {
  return new Promise((resolve) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
  });
}

async function serve(request, response) {
  const url = new URL(request.url ?? "/", "http://127.0.0.1");
  const route = url.pathname.replace(/^\/+/u, "").split("/")[0] ?? "";
  if (url.pathname.startsWith("/.well-known/")) {
    // `403-oauth` names an authorization server in its protected resource metadata, `403-oauth-none` names none.
    const named = /^\/\.well-known\/oauth-protected-resource\/(403-oauth(?:-none)?)$/u.exec(url.pathname)?.[1];
    if (named) {
      const origin = `http://127.0.0.1:${request.socket.localPort}`;
      const metadata = { resource: `${origin}/${named}` };
      if (named === "403-oauth") metadata.authorization_servers = [`${origin}/`];
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify(metadata));
      return;
    }
    response.writeHead(404, { "content-type": "text/plain" });
    response.end("not found");
    return;
  }
  if (route.startsWith("modern")) return modern(request, response, route);
  const status = /^(\d{3})/u.exec(route)?.[1];
  if (status) {
    const headers = { "content-type": "text/plain" };
    if (route === "401-bearer") headers["www-authenticate"] = 'Bearer realm="mock"';
    if (route === "401-basic") headers["www-authenticate"] = 'Basic realm="mock"';
    if (route === "403-scope") headers["www-authenticate"] = 'Bearer error="insufficient_scope", scope="files:write"';
    if (route === "403-scope" && request.method === "POST") {
      const message = JSON.parse((await readBody(request)) || "{}");
      if (message.method !== "tools/call") return json(response, message, "json");
    }
    response.writeHead(Number(status), headers);
    response.end(`refused ${status}`);
    return;
  }
  if (route === "slow") return;
  if (route === "key" && request.headers.authorization !== "Bearer right-key") {
    response.writeHead(401, { "content-type": "text/plain", "www-authenticate": 'Bearer realm="mock"' });
    response.end("wrong key");
    return;
  }
  if (route === "html") {
    response.writeHead(200, { "content-type": "text/html" });
    response.end("<html>login</html>");
    return;
  }
  if (request.method === "GET") {
    response.writeHead(405, { allow: "POST" });
    response.end();
    return;
  }
  if (request.method === "DELETE") {
    response.writeHead(200);
    response.end();
    return;
  }
  const message = JSON.parse((await readBody(request)) || "{}");
  if (route === "session") {
    if (message.method === "initialize") response.setHeader("mcp-session-id", "session-1");
    else if (request.headers["mcp-session-id"] !== "session-1") {
      response.writeHead(400, { "content-type": "text/plain" });
      response.end("missing session");
      return;
    }
  }
  json(response, message, route === "sse" || route === "sse-split" ? route : "json");
}

// A server of the stateless protocol `2026-07-28` only (`@modelcontextprotocol/server` 2.4, `createMcpHandler`): a
// classic request (no `mcp-method` header) gets HTTP 400. `modern-sse` sends each answer as an event stream,
// `modern-old` refuses the modern requests too.
let modernHandler = null;
async function modern(request, response, route) {
  const body = request.method === "POST" ? await readBody(request) : undefined;
  if (!request.headers["mcp-method"] || route === "modern-old") {
    response.writeHead(400, { "content-type": "application/json" });
    response.end(
      JSON.stringify({ jsonrpc: "2.0", id: null, error: { code: -32600, message: "Unsupported protocol version" } }),
    );
    return;
  }
  if (!modernHandler) {
    const server = await import("@modelcontextprotocol/server");
    modernHandler = server.createMcpHandler(() => {
      const mcp = new server.McpServer({ name: "modern-mock", version: "1" });
      for (const name of ["alpha", "beta", "gamma"])
        mcp.registerTool(name, { description: name }, async () => ({ content: [] }));
      return mcp;
    });
  }
  const answer = await modernHandler.fetch(
    new Request(`http://127.0.0.1${request.url}`, { method: request.method, headers: request.headers, body }),
  );
  const text = await answer.text();
  if (route === "modern-sse" && answer.headers.get("content-type")?.includes("application/json")) {
    response.writeHead(answer.status, { "content-type": "text/event-stream" });
    response.end(`event: message\ndata: ${text}\n\n`);
    return;
  }
  response.writeHead(answer.status, Object.fromEntries(answer.headers));
  response.end(text);
}

function json(response, message, kind) {
  const reply = answer("http", message);
  if (!reply) {
    response.writeHead(202);
    response.end();
    return;
  }
  if (kind === "json") {
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify(reply));
    return;
  }
  response.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
  const event = Buffer.from(`event: message\ndata: ${JSON.stringify(reply)}\n\n`, "utf8");
  if (kind === "sse") {
    response.end(event);
    return;
  }
  // `sse-split`: cut inside the two-byte "é" (or after the first byte), then the rest a moment later.
  const text = event.toString("utf8");
  const at = Buffer.byteLength(text.slice(0, Math.max(0, text.indexOf("é"))), "utf8");
  response.write(event.subarray(0, at + 1));
  setTimeout(() => response.end(event.subarray(at + 1)), 20);
}

const [kind, mode] = process.argv.slice(2);
if (kind === "stdio") stdio(mode ?? "ok");
else {
  const server = createServer((request, response) => {
    serve(request, response).catch(() => {
      response.writeHead(500);
      response.end();
    });
  });
  server.listen(0, "127.0.0.1", () => {
    const address = server.address();
    process.stdout.write(`PORT ${typeof address === "object" && address ? address.port : 0}\n`);
  });
}
