const { ipcRenderer } = require("electron");

const errors = [];
const record = (kind, text) => {
  const value = String(text).slice(0, 2000);
  errors.push({ kind, text: value, at: performance.now() });
  ipcRenderer.invoke("runner", { cmd: "log", text: `${kind}: ${value}` }).catch(() => undefined);
};
window.__runnerErrors = errors;
window.addEventListener("error", (event) => record("error", event.error?.stack ?? event.message));
window.addEventListener("unhandledrejection", (event) => record("unhandledrejection", event.reason?.stack ?? event.reason));
const error = console.error.bind(console);
console.error = (...args) => {
  record("console.error", args.map((value) => value?.stack ?? value).join(" "));
  error(...args);
};
const warn = console.warn.bind(console);
console.warn = (...args) => {
  record("console.warn", args.map((value) => value?.stack ?? value).join(" "));
  warn(...args);
};
window.__runner = {
  host: "chromium",
  call: (message) => ipcRenderer.invoke("runner", message),
};
