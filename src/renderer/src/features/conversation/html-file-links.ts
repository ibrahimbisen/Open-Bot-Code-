import { isHtmlFileName } from "@codebot/contracts/attachment-files";

export type FileLinkTarget = { kind: "shared"; path: string } | { kind: "workspace"; agentId: string; path: string };

export interface FileOpenRoute {
  name: string;
  serverId: string;
  hostedRuntime: boolean;
  openInBrowser: () => Promise<void>;
  openInApp: () => void;
}

// A chat link or a file card for a local HTML file opens the file in the default browser of this
// computer. A file on a joined server, a file in the web client and every other file type keep the
// in-app behavior. If the browser open fails, the in-app view opens.
export function routeFileOpen(route: FileOpenRoute): "browser" | "app" {
  if (route.serverId !== "local" || route.hostedRuntime || !isHtmlFileName(route.name)) {
    route.openInApp();
    return "app";
  }
  void route.openInBrowser().catch(() => route.openInApp());
  return "browser";
}
