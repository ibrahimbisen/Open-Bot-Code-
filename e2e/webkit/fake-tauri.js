(() => {
  const listeners = [];
  const invokes = [];
  window.__TAURI_INTERNALS__ = { metadata: { currentWebview: { label: "main" }, currentWindow: { label: "main" } } };
  window.__TAURI__ = {
    core: {
      invoke: (cmd, args) => {
        invokes.push({ cmd, args });
        return Promise.resolve(null);
      },
    },
    event: {
      listen: (name, callback, options) => {
        const entry = { name, callback, target: options?.target ?? null };
        listeners.push(entry);
        return Promise.resolve(() => listeners.splice(listeners.indexOf(entry), 1));
      },
    },
  };
  window.__fakeTauri = {
    invokes,
    targets: (name) => listeners.filter((entry) => entry.name === name).map((entry) => entry.target),
    emit: (name, payload) => {
      for (const entry of listeners.filter((item) => item.name === name))
        entry.callback({ event: name, id: 0, payload });
    },
  };
})();
