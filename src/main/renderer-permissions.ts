import { isVelmPageUrl } from "./content-security-policy";
import { isTrustedRendererUrl } from "./trusted-renderer";

interface RendererPermissionDetails {
  mediaType?: string;
  requestingUrl?: string;
}

/**
 * The Velm page (`/velm/`, a subframe of the trusted renderer, flag `CODEBOT_VELM`) talks to velmd on 127.0.0.1.
 * Chromium's Local Network Access can ask for that; only this page may have it, and no page gets the local network.
 */
const VELM_LOOPBACK_PERMISSIONS: ReadonlySet<string> = new Set(["local-network-access", "loopback-network"]);

function isVelmLoopback(permission: string, url: string | undefined, developmentUrl: string | undefined): boolean {
  return (
    VELM_LOOPBACK_PERMISSIONS.has(permission) &&
    url !== undefined &&
    isVelmPageUrl(url) &&
    isTrustedRendererUrl(url, developmentUrl)
  );
}

export function canCheckRendererPermission(
  permission: string,
  requestingOrigin: string,
  details: RendererPermissionDetails,
  developmentUrl = process.env.ELECTRON_RENDERER_URL,
): boolean {
  if (!isTrustedRendererUrl(requestingOrigin, developmentUrl)) return false;
  if (isVelmLoopback(permission, details.requestingUrl, developmentUrl)) return true;
  if (permission === "clipboard-sanitized-write" || permission === "geolocation") return true;
  return permission === "media" && details.mediaType === "audio";
}

interface RendererPermissionRequest {
  requestingUrl: string;
  isMainFrame: boolean;
  mediaTypes?: readonly string[];
}

export function canRequestRendererPermission(
  permission: string,
  request: RendererPermissionRequest,
  developmentUrl = process.env.ELECTRON_RENDERER_URL,
): boolean {
  if (!request.isMainFrame) return isVelmLoopback(permission, request.requestingUrl, developmentUrl);
  if (!isTrustedRendererUrl(request.requestingUrl, developmentUrl)) return false;
  if (permission === "clipboard-sanitized-write" || permission === "geolocation") return true;
  const mediaTypes = request.mediaTypes ?? [];
  return permission === "media" && mediaTypes.length > 0 && mediaTypes.every((mediaType) => mediaType === "audio");
}
