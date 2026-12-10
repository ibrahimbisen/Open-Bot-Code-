(async () => {
  const w = window.__walk;
  const shots = [];
  const only = new URLSearchParams(location.search).get("walk");
  const wanted = (name) => !only || only.split(",").some((part) => name.startsWith(part));

  const button = (text, root) => w.find("button, [role=button], a[href]", text, root);
  const need = async (selector, text, what, timeout = 8_000) =>
    w.waitFor(() => w.find(selector, text), timeout, what ?? `${selector} ${String(text ?? "")}`);
  const needButton = (text, timeout) => need("button, [role=button], a[href]", text, `button ${String(text)}`, timeout);
  const menuItem = (text) => need("[role=menuitem], [role=menuitemradio], [role=menuitemcheckbox], [role=option]", text, `menu item ${String(text)}`);
  const openLayer = () =>
    w.all("[role=dialog], [role=menu], [role=listbox], [data-popper-positioner] > *, [role=tooltip]").filter(w.visible);

  async function closeLayers() {
    for (let attempt = 0; attempt < 4 && openLayer().length > 0; attempt += 1) {
      await w.key(document.activeElement ?? document.body, "Escape", { code: "Escape", wait: 250 });
    }
  }

  async function home() {
    await closeLayers();
    const agents = button("Agents");
    if (agents) await w.click(agents, { wait: 400 });
    const chief = w.find("button", /^Chief, /u);
    if (chief) await w.click(chief, { wait: 500 });
    await closeLayers();
  }

  async function screen(name, action, options = {}) {
    if (!wanted(name)) return;
    const record = await w.step(name, async () => {
      if (options.home !== false) await home();
      await action();
      await w.shot(name, { wait: options.wait ?? 450 });
      shots.push(name);
    });
    if (!record.ok) {
      try {
        await w.shot(`${name}.failed`, { layout: false });
      } catch {}
    }
    if (options.after) {
      try {
        await options.after();
      } catch {}
    }
  }

  async function contextMenu(element) {
    const rect = element.getBoundingClientRect();
    element.dispatchEvent(
      new MouseEvent("contextmenu", {
        bubbles: true,
        cancelable: true,
        composed: true,
        button: 2,
        buttons: 2,
        clientX: rect.left + rect.width / 2,
        clientY: rect.top + rect.height / 2,
        view: window,
      }),
    );
    await w.settle(400);
  }

  async function railPage(label, check) {
    await w.click(await needButton(label), { wait: 700 });
    if (check) await w.waitFor(check, 8_000, `${label} page content`);
  }

  await w.waitFor(() => window.codebot?.agent?.listAgents, 30_000, "codebot api");
  const agents = await window.codebot.agent.listAgents();
  const first = agents[0]?.name;
  await w.waitFor(() => first && document.body.textContent.includes(first), 30_000, "first agent");
  await w.settle(1_200);

  await screen("chat-home", async () => {
    await w.waitFor(() => w.find("[role=textbox], [contenteditable=true]"), 8_000, "composer");
  });

  await screen("chat-message-actions", async () => {
    const reaction = w.all("button").find((element) => w.label(element) === "Add reaction");
    if (!reaction) throw new Error("no message with actions");
    const entry = reaction.closest("[class*=message-entry]") ?? reaction.parentElement;
    await w.hover(entry);
    await w.click(reaction, { wait: 500 });
    await w.waitFor(() => openLayer().length > 0, 5_000, "reaction picker");
  });

  await screen("chat-more-actions-menu", async () => {
    const more = w.all("button").find((element) => w.label(element) === "More actions");
    await w.click(more, { wait: 500 });
    await w.waitFor(() => w.find("[role=menu]"), 5_000, "message menu");
  });

  await screen("chat-model-picker", async () => {
    await w.click(await needButton(/^Agent model/u), { wait: 600 });
    await w.waitFor(() => openLayer().length > 0, 5_000, "model picker");
  });

  await screen("chat-pinned-messages", async () => {
    await w.click(await needButton("Pinned messages"), { wait: 600 });
  });

  await screen("chat-add-to-prompt-menu", async () => {
    await w.click(await needButton("Add to prompt"), { wait: 500 });
    await w.waitFor(() => openLayer().length > 0, 5_000, "add menu");
  });

  await screen("chat-composer-mention", async () => {
    const composer = await need("[role=textbox][contenteditable=true], [contenteditable=true]", null, "composer");
    await w.click(composer, { wait: 150 });
    await w.typeText(composer, "Hello @");
    await w.settle(500);
  }, {
    after: async () => {
      const composer = w.find("[role=textbox][contenteditable=true], [contenteditable=true]");
      if (!composer) return;
      composer.focus();
      document.execCommand("selectAll");
      document.execCommand("delete");
      await closeLayers();
    },
  });

  await screen("chat-composer-slash", async () => {
    const composer = await need("[role=textbox][contenteditable=true], [contenteditable=true]", null, "composer");
    await w.click(composer, { wait: 150 });
    await w.typeText(composer, "/");
    await w.settle(500);
  }, {
    after: async () => {
      const composer = w.find("[role=textbox][contenteditable=true], [contenteditable=true]");
      if (!composer) return;
      composer.focus();
      document.execCommand("selectAll");
      document.execCommand("delete");
      await closeLayers();
    },
  });

  await screen("chat-tasks-expanded", async () => {
    await w.click(await needButton(/^Tasks/u), { wait: 500 });
  });

  await screen("chat-file-preview-markdown", async () => {
    await w.click(await needButton("Preview AGENTS.md"), { wait: 1_200 });
    await w.waitFor(() => openLayer().length > 0 || w.find(".side-panel, [class*=preview]"), 6_000, "markdown preview");
  });

  await screen("chat-file-preview-code", async () => {
    await w.click(await needButton("Preview start-types.d.ts"), { wait: 1_500 });
    await w.waitFor(() => openLayer().length > 0 || w.find(".side-panel, [class*=preview]"), 6_000, "code preview");
    await w.settle(800);
  });

  await screen("chat-side-panel", async () => {
    await w.click(await needButton("Open side panel"), { wait: 900 });
  });

  await screen("chat-agent-settings", async () => {
    await w.click(await needButton("View agent settings"), { wait: 900 });
  });

  await screen("chat-new-thread", async () => {
    await w.click(await needButton("New thread"), { wait: 700 });
  });

  await screen("sidebar-search", async () => {
    await w.click(await needButton("Search OpenBot Code"), { wait: 700 });
    await w.waitFor(() => openLayer().length > 0, 5_000, "search dialog");
  });

  await screen("sidebar-filter-menu", async () => {
    await w.click(await needButton("Filter chats"), { wait: 500 });
  });

  await screen("sidebar-new-menu", async () => {
    await w.click(await needButton("New agent or folder"), { wait: 500 });
  });

  await screen("sidebar-edit-tabs", async () => {
    await w.click(await needButton("Edit tabs"), { wait: 600 });
  });

  await screen("sidebar-agent-context-menu", async () => {
    const row = await w.waitFor(() => w.find("button", /^Research, /u), 5_000, "agent row");
    await contextMenu(row);
  });

  for (const page of ["Workflows", "Threads", "Usage", "Library", "Live Pages", /^Browsers/u, "My computers", "CRM"]) {
    const name = `page-${String(page).replace(/[^a-z]+/giu, "-").replace(/^-|-$/gu, "").toLowerCase()}`;
    await screen(name, async () => {
      await railPage(page);
      await w.settle(900);
    });
  }

  await screen("rail-more-menu", async () => {
    await w.click(await needButton("More"), { wait: 500 });
    await w.waitFor(() => w.find("[role=menu]"), 5_000, "more menu");
  });

  await screen("page-providers", async () => {
    await w.click(await needButton("More"), { wait: 500 });
    await w.click(await menuItem("Providers"), { wait: 900 });
  });

  await screen("rail-help-menu", async () => {
    await w.click(await needButton("Help"), { wait: 500 });
    await w.waitFor(() => w.find("[role=menu]"), 5_000, "help menu");
  });

  await screen("help-report-problem", async () => {
    await w.click(await needButton("Help"), { wait: 500 });
    await w.click(await menuItem("Report a problem"), { wait: 900 });
  });

  await screen("help-send-feedback", async () => {
    await w.click(await needButton("Help"), { wait: 500 });
    await w.click(await menuItem("Send feedback"), { wait: 900 });
  });

  await screen("rail-server-menu", async () => {
    await w.click(await needButton("Open server menu for Local"), { wait: 500 });
    await w.waitFor(() => w.find("[role=menu]"), 5_000, "server menu");
  });

  await screen("server-add", async () => {
    await w.click(await needButton("Open server menu for Local"), { wait: 500 });
    await w.click(await menuItem("Add a server"), { wait: 900 });
  });

  const settingsTabs = async () => w.all("[role=tab]").filter((tab) => w.visible(tab) && tab.closest("nav, [role=tablist], aside"));

  if (wanted("settings")) {
    await home();
    await w.click(await needButton("Settings"), { wait: 900 });
    const tabs = (await settingsTabs()).map((tab) => w.label(tab));
    await w.write("settings-tabs.json", tabs);
    for (const label of tabs) {
      const name = `settings-${label.replace(/[^a-z]+/giu, "-").replace(/^-|-$/gu, "").toLowerCase()}`;
      await screen(name, async () => {
        if (!w.find("input", "Search settings")) await w.click(await needButton("Settings"), { wait: 900 });
        const tab = (await settingsTabs()).find((element) => w.label(element) === label);
        if (!tab) throw new Error(`settings tab ${label} is gone`);
        await w.click(tab, { wait: 700 });
      }, { home: false });
    }
    await closeLayers();
  }

  if (wanted("server-settings")) {
    await home();
    await w.click(await needButton("Open server menu for Local"), { wait: 500 });
    await w.click(await menuItem("Server settings"), { wait: 1_000 });
    const tabs = (await settingsTabs()).map((tab) => w.label(tab));
    await w.write("server-settings-tabs.json", tabs);
    for (const label of tabs) {
      const name = `server-settings-${label.replace(/[^a-z]+/giu, "-").replace(/^-|-$/gu, "").toLowerCase()}`;
      await screen(name, async () => {
        const tab = (await settingsTabs()).find((element) => w.label(element) === label);
        if (!tab) throw new Error(`server settings tab ${label} is gone`);
        await w.click(tab, { wait: 800 });
      }, { home: false });
    }
  }

  if (wanted("dark")) {
    await window.__runner.call({ cmd: "appearance", value: "dark" });
    await w.settle(800);
    for (const [name, open] of [
      ["dark-chat-home", async () => {}],
      ["dark-model-picker", async () => w.click(await needButton(/^Agent model/u), { wait: 600 })],
      ["dark-page-usage", async () => railPage("Usage")],
    ]) {
      await screen(name, open);
    }
    await window.__runner.call({ cmd: "appearance", value: "light" });
  }

  await w.write("shots.json", shots);
  await w.done(0);
})();
