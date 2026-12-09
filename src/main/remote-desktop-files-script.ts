import { type RemoteViewerParents, remoteViewerParentTest } from "./remote-desktop-viewer-parents";

export function remoteDesktopFilesScript(parents: RemoteViewerParents): string {
  return `{
const FILE_PARENT = ${remoteViewerParentTest(parents)};
const FILES_SESSION = /\\/sessions\\/([A-Za-z0-9-]+)\\/moonlight(?:\\/|$)/.exec(location.pathname)?.[1];
const FILE_PATH = /^codebot-files\\/[A-Za-z0-9_\\/.?=&-]{0,300}$/;
const FILE_METHODS = new Set(["GET", "POST", "PUT", "DELETE"]);
const fileFetches = new Map();
addEventListener("dragenter", (event) => {
  if (parent !== window && event.dataTransfer?.types.includes("Files") && FILES_SESSION) {
    parent.postMessage({ source: "codebot-moonlight", type: "file-drag", sessionId: FILES_SESSION }, "*");
  }
}, true);
addEventListener("message", async (event) => {
  if (parent === window || event.source !== parent || !FILE_PARENT(event.origin)) return;
  const data = event.data;
  if (data?.source !== "codebot" || typeof data.id !== "string" || data.id.length > 64) return;
  if (data.type === "file-fetch-cancel") {
    fileFetches.get(data.id)?.abort();
    return;
  }
  if (data.type !== "file-fetch" || !FILE_METHODS.has(data.method)) return;
  if (typeof data.path !== "string" || !FILE_PATH.test(data.path) || data.path.includes("..") || fileFetches.has(data.id)) return;
  const control = new AbortController();
  fileFetches.set(data.id, control);
  const reply = { source: "codebot-moonlight", type: "file-fetch-result", sessionId: FILES_SESSION, id: data.id, status: 0, body: "" };
  try {
    const headers = typeof data.contentType === "string" ? { "Content-Type": data.contentType } : {};
    const body = data.body instanceof Blob || typeof data.body === "string" ? data.body : undefined;
    const response = await fetch(data.path, { method: data.method, headers, body, signal: control.signal, cache: "no-store" });
    reply.status = response.status;
    reply.body = (await response.text()).slice(0, 4096);
  } catch {
    reply.status = 0;
  }
  fileFetches.delete(data.id);
  parent.postMessage(reply, event.origin);
});
}
`;
}
