void (async () => {
  const w = window.__walk;
  const only = window.__runner.walk ?? new URLSearchParams(location.search).get("walk");
  const wanted = (name) => !only || only.split(",").some((part) => name.startsWith(part));
  const shots = [];
  const needButton = (text, timeout = 8_000) =>
    w.waitFor(() => w.find("button, [role=button], a[href]", text), timeout, `button ${String(text)}`);
  const openLayer = () =>
    w.all("[role=dialog], [role=menu], [role=listbox], [data-popper-positioner] > *").filter(w.visible);
  async function closeLayers() {
    for (let attempt = 0; attempt < 4 && openLayer().length > 0; attempt += 1)
      await w.key(document.activeElement ?? document.body, "Escape", { code: "Escape", wait: 250 });
  }
  async function screen(name, action) {
    if (!wanted(name)) return;
    await w.step(name, async () => {
      await closeLayers();
      await action();
      await w.shot(name, { wait: 450 });
      shots.push(name);
    });
  }
  const visibleText = () => (document.body?.innerText ?? "").replace(/\s+/gu, " ").trim();

  await w.waitFor(() => window.codebot && document.querySelector(".app-frame"), 30_000, "the app frame");
  await w.settle(2_500);
  await w.write("app-state.json", {
    groups: Object.keys(window.codebot ?? {}).length,
    title: document.title,
    text: visibleText().slice(0, 1_500),
    buttons: w
      .all("button, [role=button], [role=tab]")
      .filter(w.visible)
      .map((element) => w.label(element))
      .filter(Boolean),
  });

  await screen("app-boot", async () => {});

  await screen("app-rail-help-menu", async () => {
    await w.click(await needButton("Help"), { wait: 500 });
    await w.waitFor(() => w.find("[role=menu]"), 5_000, "help menu");
  });

  await screen("app-rail-more-menu", async () => {
    await w.click(await needButton("More"), { wait: 500 });
    await w.waitFor(() => w.find("[role=menu]"), 5_000, "more menu");
  });

  if (wanted("app-settings")) {
    await closeLayers();
    await w.step("app-settings-open", async () => {
      await w.click(await needButton("Settings"), { wait: 1_200 });
      await w.waitFor(() => w.find("input", "Search settings"), 8_000, "settings");
    });
    const tabs = w
      .all("[role=tab]")
      .filter((tab) => w.visible(tab) && tab.closest("nav, [role=tablist], aside"))
      .map((tab) => w.label(tab));
    await w.write("app-settings-tabs.json", tabs);
    for (const label of tabs) {
      const name = `app-settings-${label
        .replace(/[^a-z]+/giu, "-")
        .replace(/^-|-$/gu, "")
        .toLowerCase()}`;
      if (!wanted(name)) continue;
      await w.step(name, async () => {
        if (!w.find("input", "Search settings")) await w.click(await needButton("Settings"), { wait: 1_200 });
        const tab = w.all("[role=tab]").find((element) => w.visible(element) && w.label(element) === label);
        if (!tab) throw new Error(`settings tab ${label} is gone`);
        await w.click(tab, { wait: 900 });
        await w.shot(name, { wait: 450 });
        shots.push(name);
      });
    }
    await closeLayers();
  }

  await w.write("shots.json", shots);
  await w.done(0);
})().catch(async (error) => {
  const w = window.__walk;
  await w.step("walk-start", async () => {
    throw error;
  });
  await w.done(1);
});
