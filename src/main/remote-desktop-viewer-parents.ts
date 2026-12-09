export interface RemoteViewerParents {
  origins: readonly string[];
  loopback: boolean;
}

export const PACKAGED_APP_ORIGIN = "codebot-app://app";

export function defaultRemoteViewerParents(developmentUrl = process.env.ELECTRON_RENDERER_URL): RemoteViewerParents {
  return { origins: [PACKAGED_APP_ORIGIN], loopback: Boolean(developmentUrl) };
}

export function remoteViewerParentTest(parents: RemoteViewerParents): string {
  const loopback = parents.loopback
    ? String.raw`|| /^http:\/\/(?:localhost|127\.0\.0\.1|\[::1\]):\d{1,5}$/.test(origin)`
    : "";
  return `((origin) => ${JSON.stringify(parents.origins)}.includes(origin) ${loopback})`;
}
