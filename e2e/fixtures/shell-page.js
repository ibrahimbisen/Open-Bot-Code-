(async () => {
  const tauri = window.__TAURI__;
  if (!tauri?.core?.invoke) return;
  const report = (kind, data) =>
    tauri.core.invoke("spike_report", { kind, data: JSON.stringify(data) }).catch(() => undefined);
  const started = performance.now();
  await report("e2e-hello", {
    href: location.href,
    visibility: document.visibilityState,
    focus: document.hasFocus(),
  });
  const wait = async (test, ms) => {
    const end = performance.now() + ms;
    while (performance.now() < end) {
      if (test()) return true;
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    return test();
  };
  const rendered = await wait(
    () => Boolean(window.codebot?.explorer && document.getElementById("root")?.childElementCount),
    5000,
  );
  const ipc = {};
  const call = async (name, run) => {
    const at = performance.now();
    try {
      const value = await run();
      ipc[name] = { ok: true, ms: Math.round(performance.now() - at), error: null };
      return value;
    } catch (error) {
      ipc[name] = {
        ok: false,
        ms: Math.round(performance.now() - at),
        error: String(error?.message ?? error).slice(0, 300),
      };
      return null;
    }
  };
  const ping = await call("spike:ping", () =>
    tauri.core.invoke("ipc_invoke", { channel: "spike:ping", args: ["e2e"] }),
  );
  const agents = (await call("agent.listAgents (preview mock)", () => window.codebot.agent.listAgents())) ?? [];
  const scope = { agentId: agents[0]?.id ?? "e2e" };
  const roots = await call("explorer.roots", () => window.codebot.explorer.roots(scope));
  const root = roots?.roots?.[0]?.path ?? null;
  const listed = root ? await call("explorer.list", () => window.codebot.explorer.list({ scope, path: root })) : null;
  await report("e2e-page", {
    ms: Math.round(performance.now() - started),
    rendered,
    rootChildren: document.getElementById("root")?.childElementCount ?? 0,
    title: document.title,
    visibility: document.visibilityState,
    focus: document.hasFocus(),
    pong: ping?.pong ?? null,
    agents: Array.isArray(agents) ? agents.length : 0,
    root,
    entries: (listed?.entries ?? []).map((entry) => entry.name).slice(0, 10),
    ipc,
  });
})().catch(() => undefined);
