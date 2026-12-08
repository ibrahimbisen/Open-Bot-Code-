import { isPublicAddress } from "../../backend/network-address";

const NETWORK_PROTOCOLS = new Set(["http:", "https:", "ws:", "wss:"]);
const INLINE_PROTOCOLS = new Set(["data:", "blob:"]);

export type LivePageAddressLookup = (hostname: string) => Promise<readonly string[]>;

export function livePageRequestKind(address: string): "inline" | "network" | "other" {
  if (!URL.canParse(address)) return "other";
  const { protocol } = new URL(address);
  if (INLINE_PROTOCOLS.has(protocol)) return "inline";
  return NETWORK_PROTOCOLS.has(protocol) ? "network" : "other";
}

export async function reachesPublicNetwork(address: string, lookup: LivePageAddressLookup): Promise<boolean> {
  if (!URL.canParse(address)) return false;
  const host = new URL(address).hostname.toLowerCase().replace(/\.$/, "");
  if (host === "" || host === "localhost" || host.endsWith(".localhost") || host.endsWith(".local")) return false;
  const literal = host.startsWith("[") || /^[\d.]+$/.test(host);
  const addresses = literal ? [host] : await lookup(host).catch(() => []);
  return addresses.length > 0 && addresses.every(isPublicAddress);
}
