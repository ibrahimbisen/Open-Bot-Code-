// Records acpMcpServers (src/backend/mcp-provider-shapes.ts) of the TypeScript code into
// tests/fixtures/acp-mcp.cases.json, for acp_mcp.rs. Run: bun crates/providers/tests/ts/record-acp-mcp.ts
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { acpMcpServers, grokMcpServerName } from "../../../../src/backend/mcp-provider-shapes";

process.env.CASE_PASS_A = "from-env";
const stdio = (name: string, extra: Record<string, unknown> = {}, usable: Record<string, unknown> = {}) => ({
  config: { id: `id-${name}`, name, transport: "stdio", command: "run", args: [], workingDirectory: "", env: [], envPassthrough: [], headers: [], url: "", enabled: true, ...extra },
  command: "/bin/run",
  args: ["--x"],
  workingDirectory: "",
  path: null,
  url: "",
  authorization: null,
  proxied: false,
  ...usable,
});
const http = (name: string, extra: Record<string, unknown> = {}, usable: Record<string, unknown> = {}) => ({
  config: { id: `id-${name}`, name, transport: "http", command: "", args: [], workingDirectory: "", env: [], envPassthrough: [], headers: [], url: "https://x/y", enabled: true, ...extra },
  command: "",
  args: [],
  workingDirectory: "",
  path: null,
  url: "https://x/y",
  authorization: null,
  proxied: false,
  ...usable,
});
const broken = (name: string) => ({ config: stdio(name).config, error: "nope", reason: "command_not_found" });

interface Case { name: string; servers: unknown[]; own?: string[]; grok?: boolean; relaysStdio?: boolean; limit?: number | null }
const cases: Case[] = [
  { name: "empty", servers: [] },
  { name: "stdio with env", servers: [stdio("alpha", { env: [{ key: "A", value: "1" }, { key: "B", value: "2" }], envPassthrough: ["CASE_PASS_A", "CASE_MISSING"] }, { path: "/usr/bin:/bin" })] },
  { name: "http with headers", servers: [http("web", { headers: [{ key: "X-Key", value: "k" }] }, { authorization: "tok" })] },
  { name: "http authorization named", servers: [http("web", { headers: [{ key: "authorization", value: "Basic z" }] }, { authorization: "tok" })] },
  { name: "http proxied", servers: [http("web", { headers: [{ key: "X-Key", value: "k" }] }, { authorization: "tok", proxied: true, url: "http://127.0.0.1:1/p" })] },
  { name: "http proxied without token", servers: [http("web", {}, { proxied: true })] },
  { name: "name sanitised", servers: [stdio("my server.v2")] },
  { name: "unusable dropped", servers: [broken("bad"), stdio("good")] },
  { name: "working directory dropped", servers: [stdio("wd", { workingDirectory: "/w" }, { workingDirectory: "/w" })] },
  { name: "working directory relayed", servers: [stdio("wd", { workingDirectory: "/w" }, { workingDirectory: "/w" })], relaysStdio: true },
  { name: "own name renamed", servers: [stdio("tools")], own: ["tools"] },
  { name: "own name renamed twice", servers: [stdio("tools")], own: ["tools", "codebot_tools"] },
  { name: "reserved renamed taken", servers: [stdio("codebot")], own: ["codebot"] },
  { name: "computer use keeps name", servers: [stdio("computer_use", { id: "codebot-computer-use" })], own: ["computer_use"] },
  { name: "duplicate names after sanitising", servers: [stdio("a b"), stdio("a.b")] },
  { name: "configured name conflict", servers: [stdio("tools"), stdio("codebot_tools")], own: ["tools", "codebot_tools2"] },
  { name: "limit", servers: [stdio("a"), stdio("b"), stdio("c")], limit: 2 },
  { name: "limit zero", servers: [stdio("a")], limit: 0 },
  { name: "grok names", servers: [stdio("a__b__"), stdio("9x"), stdio("___")], grok: true },
];
const out = cases.map((c) => {
  const result = acpMcpServers(
    c.servers as never,
    c.own ?? [],
    c.grok ? grokMcpServerName : undefined,
    c.relaysStdio ?? false,
    c.limit ?? Number.POSITIVE_INFINITY,
  );
  return { name: c.name, servers: c.servers, own: c.own ?? [], grok: c.grok ?? false, relaysStdio: c.relaysStdio ?? false, limit: c.limit ?? null, result };
});
writeFileSync(resolve(import.meta.dirname, "../fixtures/acp-mcp.cases.json"), `${JSON.stringify(out, null, 1)}\n`);
console.log("cases", out.length);
