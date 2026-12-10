(() => {
  const runner = window.__runner;
  const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
  const frame = () => new Promise((done) => requestAnimationFrame(() => done()));
  const runningAnimations = () =>
    document.getAnimations().filter((animation) => {
      if (animation.playState !== "running") return false;
      const end = animation.effect?.getComputedTiming?.().endTime;
      return typeof end === "number" && Number.isFinite(end);
    });
  const animationsDone = async (limit = 4_000) => {
    const started = performance.now();
    while (runningAnimations().length > 0 && performance.now() - started < limit) {
      await Promise.race([Promise.allSettled(runningAnimations().map((animation) => animation.finished)), sleep(250)]);
      await frame();
    }
  };
  const settle = async (ms = 250) => {
    await frame();
    await frame();
    await sleep(ms);
    await animationsDone();
    await frame();
  };
  const visible = (element) => {
    if (!(element instanceof Element)) return false;
    const rect = element.getBoundingClientRect();
    if (rect.width < 1 || rect.height < 1) return false;
    const style = getComputedStyle(element);
    return style.visibility !== "hidden" && style.display !== "none" && Number(style.opacity) > 0.01;
  };
  const all = (selector, root = document) => [...root.querySelectorAll(selector)];
  const label = (element) =>
    (element.getAttribute("aria-label") || element.getAttribute("title") || element.textContent || "")
      .replace(/\s+/gu, " ")
      .trim();
  const waitFor = async (find, timeout = 10_000, what = "condition") => {
    const started = performance.now();
    for (;;) {
      let value;
      try {
        value = find();
      } catch {
        value = undefined;
      }
      if (value) return value;
      if (performance.now() - started > timeout) throw new Error(`timed out waiting for ${what}`);
      await sleep(80);
    }
  };
  const find = (selector, text, root = document) => {
    const wanted = typeof text === "string" ? text.toLowerCase() : null;
    return all(selector, root).find((element) => {
      if (!visible(element)) return false;
      if (text instanceof RegExp) return text.test(label(element));
      if (wanted === null) return true;
      const value = label(element).toLowerCase();
      return value === wanted || value.startsWith(wanted);
    });
  };
  const centre = (element) => {
    const rect = element.getBoundingClientRect();
    return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
  };
  const pointer = (element, type, extra = {}) => {
    const { x, y } = centre(element);
    const init = {
      bubbles: true,
      cancelable: true,
      composed: true,
      clientX: x,
      clientY: y,
      screenX: x,
      screenY: y,
      button: 0,
      buttons: type.endsWith("down") || type.endsWith("move") ? 1 : 0,
      pointerId: 1,
      pointerType: "mouse",
      isPrimary: true,
      view: window,
      ...extra,
    };
    const Constructor = type.startsWith("pointer") ? PointerEvent : MouseEvent;
    return element.dispatchEvent(new Constructor(type, init));
  };
  const click = async (element, options = {}) => {
    if (!element) throw new Error("click: no element");
    element.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    pointer(element, "pointerover");
    pointer(element, "pointerenter");
    pointer(element, "mouseover");
    pointer(element, "pointermove", { buttons: 0 });
    pointer(element, "pointerdown");
    pointer(element, "mousedown");
    if (options.focus !== false && typeof element.focus === "function") element.focus({ preventScroll: true });
    pointer(element, "pointerup");
    pointer(element, "mouseup");
    pointer(element, "click");
    await settle(options.wait ?? 300);
  };
  const nativeClick = async (element, options = {}) => {
    if (!element) throw new Error("nativeClick: no element");
    element.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    await frame();
    const { x, y } = centre(element);
    await runner.call({ cmd: "click", x, y, count: options.count ?? 1 });
    if (options.leave !== false) await runner.call({ cmd: "leave" });
    await settle(options.wait ?? 300);
  };
  const nativeType = async (text, options = {}) => {
    await runner.call({ cmd: "type", text });
    await settle(options.wait ?? 300);
  };
  const hover = async (element) => {
    pointer(element, "pointerover", { buttons: 0 });
    pointer(element, "pointerenter", { buttons: 0 });
    pointer(element, "mouseover", { buttons: 0 });
    pointer(element, "mouseenter", { buttons: 0 });
    pointer(element, "pointermove", { buttons: 0 });
    pointer(element, "mousemove", { buttons: 0 });
    await settle(250);
  };
  const key = async (target, keyName, options = {}) => {
    const element = target ?? document.activeElement ?? document.body;
    const init = {
      key: keyName,
      code: options.code ?? keyName,
      bubbles: true,
      cancelable: true,
      composed: true,
      ...options,
    };
    element.dispatchEvent(new KeyboardEvent("keydown", init));
    if (options.press !== false) element.dispatchEvent(new KeyboardEvent("keyup", init));
    await settle(options.wait ?? 200);
  };
  const pressEscape = () => key(document.activeElement, "Escape", { code: "Escape" });
  const typeText = async (element, text) => {
    element.focus();
    if (element.isContentEditable) {
      document.execCommand("insertText", false, text);
    } else {
      const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(element), "value")?.set;
      setter?.call(element, `${element.value ?? ""}${text}`);
      element.dispatchEvent(new InputEvent("input", { bubbles: true, data: text, inputType: "insertText" }));
    }
    await settle(150);
  };
  const interactive = () =>
    all(
      "button, a[href], [role=button], [role=tab], [role=menuitem], [role=option], [role=switch], [role=checkbox], input, select, textarea, [contenteditable=true]",
    )
      .filter(visible)
      .map((element) => {
        const rect = element.getBoundingClientRect();
        return {
          tag: element.tagName.toLowerCase(),
          role: element.getAttribute("role"),
          label: label(element).slice(0, 80),
          cls: String(element.className?.baseVal ?? element.className ?? "").slice(0, 80),
          x: Math.round(rect.left),
          y: Math.round(rect.top),
          w: Math.round(rect.width),
          h: Math.round(rect.height),
        };
      });
  const scrollState = () =>
    all(".conversation-scroll, .app-frame-panes, [role=tree]").map((element) => ({
      cls: String(element.className).slice(0, 60),
      top: Math.round(element.scrollTop),
      left: Math.round(element.scrollLeft),
      height: element.scrollHeight,
      client: element.clientHeight,
      width: element.clientWidth,
    }));
  const layout = (root = document.body) => {
    const items = [];
    const walk = (element, depth) => {
      if (depth > 40 || items.length > 6000) return;
      for (const child of element.children) {
        if (!visible(child)) continue;
        const rect = child.getBoundingClientRect();
        const style = getComputedStyle(child);
        items.push({
          path: `${child.tagName.toLowerCase()}${child.id ? `#${child.id}` : ""}${typeof child.className === "string" && child.className ? `.${child.className.trim().split(/\s+/u).slice(0, 3).join(".")}` : ""}`,
          depth,
          x: Math.round(rect.left),
          y: Math.round(rect.top),
          w: Math.round(rect.width),
          h: Math.round(rect.height),
          font: `${style.fontFamily.split(",")[0]} ${style.fontSize} ${style.fontWeight}`,
          text: child.children.length === 0 ? (child.textContent ?? "").trim().slice(0, 40) : "",
        });
        walk(child, depth + 1);
      }
    };
    walk(root, 0);
    return items;
  };
  const errors = () => (window.__runnerErrors ?? []).slice();
  const results = [];
  const step = async (name, action) => {
    const started = performance.now();
    const errorCount = errors().length;
    const record = { name, ok: true, ms: 0, error: null, newErrors: [] };
    try {
      await action();
    } catch (error) {
      if (error?.skipped === true) record.skipped = String(error.message);
      else {
        record.ok = false;
        record.error = `${String(error?.message ?? error)}\n${String(error?.stack ?? "")}`.slice(0, 1500);
      }
    }
    record.ms = Math.round(performance.now() - started);
    record.newErrors = errors()
      .slice(errorCount)
      .filter((entry) => entry.kind !== "console.warn");
    results.push(record);
    await runner.call({
      cmd: "log",
      text: `step ${name}: ${record.skipped ? `skipped: ${record.skipped}` : record.ok ? "ok" : `FAILED ${record.error}`} (${record.ms} ms, ${record.newErrors.length} errors)`,
    });
    return record;
  };
  const shot = async (name, options = {}) => {
    await settle(options.wait ?? 350);
    const reply = await runner.call({ cmd: "snapshot", name, rect: options.rect });
    if (options.layout !== false) {
      await runner.call({
        cmd: "write",
        name: `${name}.layout.json`,
        text: JSON.stringify({ name, interactive: interactive(), layout: layout(), scroll: scrollState() }),
      });
    }
    return reply;
  };
  const write = (name, value) =>
    runner.call({ cmd: "write", name, text: typeof value === "string" ? value : JSON.stringify(value, null, 1) });
  const done = async (code = 0) => {
    await write("steps.json", { host: runner.host, results, errors: errors() });
    await runner.call({ cmd: "done", code });
  };
  window.__walk = {
    sleep,
    frame,
    settle,
    visible,
    all,
    label,
    waitFor,
    find,
    click,
    nativeClick,
    nativeType,
    hover,
    key,
    escape: pressEscape,
    typeText,
    interactive,
    layout,
    errors,
    step,
    shot,
    write,
    done,
    results,
    host: runner.host,
    webkit: runner.host !== "chromium",
    shell: runner.host === "tauri",
    skip: (reason) => {
      throw Object.assign(new Error(reason), { skipped: true });
    },
  };
})();
