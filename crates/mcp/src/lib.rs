//! The MCP servers of the agents for the app without a TypeScript main process. Ports of `src/backend/mcp-*.ts` and
//! `src/backend/local-mcp-bridge.ts`: the server shapes that the providers get (`mcp-provider-shapes.ts`), the MCP
//! client over stdio and HTTP with the probe and tool calls (`mcp-probe.ts`), OAuth sign-ins (`mcp-oauth-provider.ts`),
//! the sign-in proxy (`mcp-oauth-proxy.ts`), the stdio relay (`mcp-stdio-relay.ts`) and the redaction
//! (`mcp-redaction.ts`). Owner: AGENT-ATTN.
//!
//! The agent host (`codebot-agent-host`, module `mcp`) holds the gateway (`agent/mcp-gateway.ts`), the server store and
//! the AgentService methods on top of this crate.
