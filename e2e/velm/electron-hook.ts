/**
 * The script the Electron driver runs in the app's main process before the app's own code (`real-app.ts`): it keeps
 * every window hidden and out of full screen, and counts the permission questions the app answers. Its own module so
 * that `fullscreen-guard.check.ts` can run it against a fake `electron`.
 */
export function startHook(launcher: string, allowFullScreen: boolean): string {
  return `(() => {
  process.execPath = ${JSON.stringify(launcher)};
  const { app, BrowserWindow, Notification, session, shell } = require("electron");
  globalThis.__velmQa = { htmlFullScreen: [], windowFullScreen: [], external: [], permissions: {} };
  const qa = globalThis.__velmQa;
  // The real one, kept before the stub below: a window that still goes native full screen is taken out at once.
  const leaveFullScreen = BrowserWindow.prototype.setFullScreen;
  try { shell.openExternal = async (url) => { qa.external.push(String(url)); }; } catch {}
  // Every permission question the app's own handlers answer (session-configuration.ts), counted by kind, name,
  // requesting page and answer: Chromium's Local Network Access asks before a page reaches a loopback address.
  const note = (kind, permission, url, mainFrame, answer) => {
    let page = String(url ?? "");
    try { const parsed = new URL(page); page = parsed.protocol + "//" + parsed.host + parsed.pathname; } catch {}
    const key = [kind, permission, page, mainFrame === undefined ? "" : mainFrame ? "main" : "sub", answer].join(" ");
    qa.permissions[key] = (qa.permissions[key] ?? 0) + 1;
  };
  // Without QA_FULLSCREEN=1 no page gets full screen: Electron asks for it as the "fullscreen" permission, and this
  // answers no before the app's own handler is asked (and when the app sets none). requestFullscreen then rejects.
  const allowFullScreen = ${JSON.stringify(allowFullScreen)};
  const refuseFullScreen = (permission, callback, details) => {
    if (allowFullScreen || permission !== "fullscreen") return false;
    note("request", permission, details?.requestingUrl, details?.isMainFrame, "refused-by-qa");
    callback(false);
    return true;
  };
  app.whenReady().then(() => {
    const target = session.defaultSession;
    const setRequest = target.setPermissionRequestHandler.bind(target);
    const setCheck = target.setPermissionCheckHandler.bind(target);
    setRequest((contents, permission, callback, details) => {
      if (!refuseFullScreen(permission, callback, details)) callback(true);
    });
    target.setPermissionRequestHandler = (handler) => setRequest((contents, permission, callback, details) => {
      if (refuseFullScreen(permission, callback, details)) return;
      if (!handler) return callback(true);
      handler(contents, permission, (granted) => { note("request", permission, details?.requestingUrl, details?.isMainFrame, granted); callback(granted); }, details);
    });
    target.setPermissionCheckHandler = (handler) => setCheck(handler && ((contents, permission, origin, details) => {
      const granted = handler(contents, permission, origin, details);
      note("check", permission, details?.requestingUrl ?? origin, details?.isMainFrame, granted);
      return granted;
    }));
  });
  const hide = (window) => {
    try { window.setOpacity(0); } catch {}
    try { window.setIgnoreMouseEvents(true); } catch {}
    try { window.setSkipTaskbar(true); } catch {}
    try { window.setFocusable(false); } catch {}
    try { window.setFullScreenable(false); } catch {}
    window.on("enter-full-screen", () => {
      qa.windowFullScreen.push("enter");
      try { leaveFullScreen.call(window, false); } catch {}
    });
    try {
      window.webContents.on("enter-html-full-screen", () => qa.htmlFullScreen.push("enter"));
      window.webContents.on("leave-html-full-screen", () => qa.htmlFullScreen.push("leave"));
    } catch {}
  };
  try {
    const showInactive = BrowserWindow.prototype.showInactive;
    BrowserWindow.prototype.show = function () { showInactive.call(this); };
    BrowserWindow.prototype.focus = function () {};
    BrowserWindow.prototype.moveTop = function () {};
    BrowserWindow.prototype.setFullScreen = function (flag) { qa.windowFullScreen.push("js:" + flag); };
  } catch {}
  try { app.focus = () => {}; } catch {}
  try { Notification.prototype.show = function () {}; } catch {}
  app.on("browser-window-created", (_event, window) => hide(window));
  if (process.platform === "darwin" && app.dock) {
    try { app.dock.show = () => Promise.resolve(); } catch {}
    try { app.dock.bounce = () => 0; } catch {}
    app.whenReady().then(() => app.dock.hide());
  }
  return true;
})()`;
}
