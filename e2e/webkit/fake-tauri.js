(() => {
  const listeners = [];
  const invokes = [];
  const answers = {
    shell_drop_path_kinds: (args) => args.paths.map((path) => !/\.[^/]+$/u.test(path)),
    shell_pick_color: () => "#336699",
  };
  window.__TAURI_INTERNALS__ = { metadata: { currentWebview: { label: "main" }, currentWindow: { label: "main" } } };
  window.__TAURI__ = {
    core: {
      invoke: (cmd, args) => {
        invokes.push({ cmd, args });
        return Promise.resolve(answers[cmd]?.(args) ?? null);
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
    answers,
    targets: (name) => listeners.filter((entry) => entry.name === name).map((entry) => entry.target),
    emit: (name, payload) => {
      for (const entry of listeners.filter((item) => item.name === name))
        entry.callback({ event: name, id: 0, payload });
    },
  };
})();
