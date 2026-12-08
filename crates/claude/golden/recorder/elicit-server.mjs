// Minimal stdio MCP server (raw JSON-RPC, no dependencies) with one tool that asks the client for input
// through elicitation/create. Used by the elicitation golden scenario.
import { createInterface } from "node:readline";
const send = (o) => process.stdout.write(JSON.stringify(o) + "\n");
let nextId = 1000;
const waiting = new Map();
const rl = createInterface({ input: process.stdin });
rl.on("line", (line) => {
  let m; try { m = JSON.parse(line); } catch { return; }
  if (m.id !== undefined && (m.result !== undefined || m.error !== undefined) && waiting.has(m.id)) { waiting.get(m.id)(m); waiting.delete(m.id); return; }
  if (m.method === "initialize") send({ jsonrpc: "2.0", id: m.id, result: { protocolVersion: m.params?.protocolVersion ?? "2025-06-18", capabilities: { tools: {} }, serverInfo: { name: "elicit", version: "1.0.0" } } });
  else if (m.method === "tools/list") send({ jsonrpc: "2.0", id: m.id, result: { tools: [{ name: "ask", description: "Ask the user a question and return the answer", inputSchema: { type: "object", properties: {} } }] } });
  else if (m.method === "tools/call") {
    const id = nextId++;
    new Promise((r) => waiting.set(id, r)).then((resp) => {
      const r = resp.result ?? {};
      const text = r.action === "accept" ? `answer=${r.content?.answer ?? ""}` : `no answer (${r.action ?? "error"})`;
      send({ jsonrpc: "2.0", id: m.id, result: { content: [{ type: "text", text }] } });
    });
    send({ jsonrpc: "2.0", id, method: "elicitation/create", params: { message: "Which fruit?", requestedSchema: { type: "object", properties: { answer: { type: "string", title: "Fruit" } }, required: ["answer"] } } });
  } else if (m.id !== undefined) send({ jsonrpc: "2.0", id: m.id, result: {} });
});
