// Runs in the Tauri shell's main window (SPIKE_EVAL_FILE, test mode: once, when the page has loaded).
// It reports when the app shows its first agent, then takes commands from the measurement driver over HTTP
// (long poll on 127.0.0.1). __PERF_CONTROL__ is replaced by the driver with the control origin.
(() => {
  const control = "__PERF_CONTROL__";
  const post = (path, body) =>
    fetch(`${control}${path}`, { method: "POST", body: JSON.stringify(body) }).catch(() => undefined);
  const invoke = (channel, args = []) => window.__TAURI__.core.invoke("ipc_invoke", { channel, args });
  const domCount = () => document.getElementsByTagName("*").length;

  function whenReady() {
    return new Promise((resolve) => {
      let name = null;
      const check = () => {
        if (!window.codebot?.agent?.listAgents) return false;
        if (name === null) {
          name = "";
          window.codebot.agent
            .listAgents()
            .then((agents) => {
              name = agents?.[0]?.name ?? "";
              if (check()) done();
            })
            .catch(() => {
              name = null;
            });
          return false;
        }
        return name !== "" && (document.body?.textContent ?? "").includes(name);
      };
      let observer = null;
      const done = () => {
        if (!observer) return;
        observer.disconnect();
        observer = null;
        resolve({ at: Date.now(), name, dom: domCount() });
      };
      observer = new MutationObserver(() => {
        if (check()) done();
      });
      observer.observe(document.documentElement, { childList: true, subtree: true, characterData: true });
      if (check()) done();
    });
  }

  async function turn() {
    const agents = await window.codebot.agent.listAgents();
    const agent = agents[0];
    const before = await window.codebot.agent.readConversation(agent.id);
    const started = Date.now();
    await window.codebot.agent.sendMessage({
      agentId: agent.id,
      text: "Hello from the RAM measurement.",
      clientMessageId: crypto.randomUUID(),
    });
    for (;;) {
      const now = await window.codebot.agent.readConversation(agent.id);
      const fresh = now.messages.filter((m) => !before.messages.some((b) => b.id === m.id));
      const replied = fresh.some((m) => m.author !== "user" && m.status !== "streaming");
      if (replied && now.activeTurnId === null) return { ms: Date.now() - started, messages: fresh.length };
      if (Date.now() - started > 120_000) throw new Error("mock turn did not finish in 120 s");
      await new Promise((r) => setTimeout(r, 300));
    }
  }

  let velmFrame = null;
  async function velm(args) {
    const info = await invoke("velm:connect-info");
    if (args.boardId === undefined) return { info: { url: info.url, port: info.port, version: info.version } };
    const apiBase = new URL(info.url).origin;
    const frame = document.createElement("iframe");
    frame.style.cssText = "position:fixed;left:64px;top:48px;width:1100px;height:740px;border:0;z-index:99999";
    const url = new URL("/velm/boards.html", location.href);
    url.searchParams.set("embed", "1");
    url.searchParams.set("board", args.boardId);
    const started = Date.now();
    const result = await new Promise((resolve) => {
      const events = [];
      const timer = setTimeout(() => resolve({ ready: false, events }), 60_000);
      window.addEventListener("message", (event) => {
        if (event.source !== frame.contentWindow) return;
        const data = event.data ?? {};
        events.push(String(data.type));
        if (data.type === "velm:hello") {
          frame.contentWindow.postMessage(
            { type: "velm:init", protocol: 1, token: info.token, apiBase, theme: "dark", colors: {} },
            location.origin,
          );
        }
        if (data.type === "velm:error") events.push(JSON.stringify(data).slice(0, 300));
        if (data.type === "velm:ready") {
          clearTimeout(timer);
          resolve({ ready: true, ms: Date.now() - started, events });
        }
      });
      frame.src = url.href;
      document.body.append(frame);
    });
    velmFrame = frame;
    let inner = { boardFrames: 0, canvas: 0 };
    for (let i = 0; i < 25 && result.ready; i++) {
      const doc = frame.contentDocument;
      const frames = doc ? [...doc.querySelectorAll("iframe")].map((f) => f.contentDocument).filter(Boolean) : [];
      inner = {
        boardFrames: frames.length,
        canvas: frames.reduce((n, d) => n + d.querySelectorAll("canvas").length, 0),
      };
      if (inner.canvas > 0) break;
      await new Promise((r) => setTimeout(r, 200));
    }
    return { ...result, ...inner, gpu: typeof navigator.gpu, frameUrl: url.pathname };
  }

  async function loop() {
    for (;;) {
      let command;
      try {
        const response = await fetch(`${control}/next`);
        command = await response.json();
      } catch {
        await new Promise((r) => setTimeout(r, 1_000));
        continue;
      }
      if (command.cmd === "stop") return;
      if (command.cmd === "idle") continue;
      let reply;
      try {
        if (command.cmd === "turn") reply = { ok: true, data: await turn() };
        else if (command.cmd === "velm") reply = { ok: true, data: await velm(command.args ?? {}) };
        else if (command.cmd === "dom") reply = { ok: true, data: { dom: domCount(), velm: velmFrame !== null } };
        else reply = { ok: false, error: `unknown command ${command.cmd}` };
      } catch (error) {
        reply = { ok: false, error: String(error?.stack ?? error).slice(0, 1_000) };
      }
      await post("/result", { cmd: command.cmd, ...reply, dom: domCount() });
    }
  }

  void post("/hello", { at: Date.now(), href: location.href });
  void whenReady().then(async (ready) => {
    await post("/ready", ready);
    await loop();
  });
})();
