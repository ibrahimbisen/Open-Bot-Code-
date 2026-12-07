export const REMOTE_DESKTOP_DISPLAY_SWITCHED_FRAME = "CodeBotDisplaySwitched";

export function remoteDesktopDisplaySwitchedFrame(displayId: string): string {
  return JSON.stringify({ [REMOTE_DESKTOP_DISPLAY_SWITCHED_FRAME]: { displayId } });
}

export function remoteDesktopDisplaySwitchScript(): string {
  return `{
const FRAME = ${JSON.stringify(REMOTE_DESKTOP_DISPLAY_SWITCHED_FRAME)};
const switchSessionId = /\\/sessions\\/([A-Za-z0-9-]+)\\/moonlight(?:\\/|$)/.exec(location.pathname)?.[1];
let lastTransport;
const switchFetch = window.fetch.bind(window);
window.fetch = (input, init) => {
  try {
    if (typeof input === "string" && input.endsWith("/viewer-state")) {
      const body = JSON.parse(init?.body ?? "{}");
      if (body.state === "connected" && (body.transport === "p2p" || body.transport === "relay")) lastTransport = body.transport;
    }
  } catch {}
  return switchFetch(input, init);
};
const reportSwitched = () => {
  const payload = { source: "codebot-moonlight", type: "viewer-state", sessionId: switchSessionId, state: "connected", ...(lastTransport ? { transport: lastTransport } : {}) };
  window.parent.postMessage(payload, "*");
  switchFetch("../viewer-state", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(payload) }).catch(() => {});
};
if (switchSessionId && window.WebSocket) {
  const SwitchSocket = window.WebSocket;
  window.WebSocket = class extends SwitchSocket {
    constructor(...args) {
      super(...args);
      this.addEventListener("message", (event) => {
        if (typeof event.data !== "string" || !event.data.includes(FRAME)) return;
        let frame;
        try {
          frame = JSON.parse(event.data);
        } catch {
          return;
        }
        if (!frame || typeof frame !== "object" || !(FRAME in frame)) return;
        event.stopImmediatePropagation();
        reportSwitched();
      });
    }
  };
}
}
`;
}
