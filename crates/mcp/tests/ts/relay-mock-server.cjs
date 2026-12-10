// CLIENT: the stdio MCP server behind the relay recordings (`record-stdio-relay.ts`) and their Rust replay
// (`crates/mcp/tests/stdio_relay.rs`). Each start appends a line to $RELAY_LAUNCHES. Modes (argv[2]):
//   ok          answers initialize, tools/list, tools/call (`fail` -> -32602), sends a log notification on calls
//   slow-init   answers initialize after 400 ms
//   exit-call   exits on tools/call
//   bad-init    answers initialize with an error
const { appendFileSync } = require("node:fs");
const mode = process.argv[2] ?? "ok";
if (process.env.RELAY_LAUNCHES) appendFileSync(process.env.RELAY_LAUNCHES, `${mode}\n`);
const write = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
let buffer = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buffer += chunk;
  for (let at = buffer.indexOf("\n"); at >= 0; at = buffer.indexOf("\n")) {
    const line = buffer.slice(0, at);
    buffer = buffer.slice(at + 1);
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      continue;
    }
    const { id, method, params } = message;
    if (id === undefined) continue;
    if (method === "initialize") {
      if (mode === "bad-init") {
        write({ id, error: { code: -32602, message: "unsupported client" } });
        continue;
      }
      const reply = () =>
        write({
          id,
          result: {
            protocolVersion: params.protocolVersion,
            capabilities: { tools: {}, logging: {} },
            serverInfo: { name: "relay-mock", version: "1.0.0" },
          },
        });
      if (mode === "slow-init") setTimeout(reply, 400);
      else reply();
    } else if (method === "tools/list") {
      write({
        id,
        result: {
          tools: [
            { name: "echo", inputSchema: { type: "object" } },
            { name: "fail", inputSchema: { type: "object" } },
          ],
        },
      });
    } else if (method === "tools/call") {
      if (mode === "exit-call") process.exit(4);
      if (params.name === "fail") {
        write({ id, error: { code: -32602, message: "bad arguments" } });
        continue;
      }
      write({ method: "notifications/message", params: { level: "info", data: `calling ${params.name}` } });
      write({ id, result: { content: [{ type: "text", text: `echo ${JSON.stringify(params.arguments)}` }] } });
    } else {
      write({ id, error: { code: -32601, message: `Method not found: ${method}` } });
    }
  }
});
