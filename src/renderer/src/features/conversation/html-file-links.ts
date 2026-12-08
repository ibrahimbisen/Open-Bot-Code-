import { isHtmlFileName } from "@codebot/contracts/attachment-files";

export type FileLinkTarget = { kind: "shared"; path: string } | { kind: "workspace"; agentId: string; path: string };

export interface FileLinkRoute {
  target: FileLinkTarget;
  serverId: string;
  hostedRuntime: boolean;
  openInBrowser: (target: FileLinkTarget) => Promise<void>;
  openInApp: () => void;
}

// A chat link to a local HTML file opens the file in the default browser of this computer. A file
// on a joined server, a file in the web client and every other file type keep the in-app view.
export function routeFileLink(route: FileLinkRoute): "browser" | "app" {
  if (route.serverId !== "local" || route.hostedRuntime || !isHtmlFileName(route.target.path)) {
    route.openInApp();
    return "app";
  }
  void route.openInBrowser(route.target).catch(() => route.openInApp());
  return "browser";
}
