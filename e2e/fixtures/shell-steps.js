(async () => {
  const origin = "__E2E_STEP_ORIGIN__";
  const token = "__E2E_STEP_TOKEN__";
  const errors = [];
  const keep = (text) => {
    if (errors.length < 200) errors.push(String(text).slice(0, 500));
  };
  const describe = (value) =>
    value instanceof Error ? `${value.message} @ ${(value.stack ?? "").split("\n")[0]}` : String(value);
  window.addEventListener("error", (event) => keep(event.error ? describe(event.error) : (event.message ?? "error")));
  window.addEventListener("unhandledrejection", (event) => keep(`unhandled rejection: ${describe(event.reason)}`));
  const consoleError = console.error.bind(console);
  console.error = (...args) => {
    keep(`console.error: ${args.map((arg) => describe(arg)).join(" ")}`);
    consoleError(...args);
  };
  const headers = { "content-type": "application/json", "x-e2e-token": token };
  const post = (path, body) => fetch(`${origin}${path}`, { method: "POST", headers, body: JSON.stringify(body) });
  const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const end = performance.now() + 30_000;
  while (!window.codebot && performance.now() < end) await pause(50);
  for (let attempt = 0; attempt < 50; attempt += 1) {
    try {
      await post("/hello", {
        href: location.href,
        visibility: document.visibilityState,
        focus: document.hasFocus(),
        hasCodebot: Boolean(window.codebot),
      });
      break;
    } catch {
      await pause(200);
    }
  }
  for (;;) {
    let step = null;
    try {
      const response = await fetch(`${origin}/next`, { headers: { "x-e2e-token": token } });
      if (response.status === 204) continue;
      if (!response.ok) {
        await pause(500);
        continue;
      }
      step = await response.json();
    } catch {
      await pause(500);
      continue;
    }
    if (!step || step.stop) break;
    let reply;
    try {
      const run = new Function(`return (${step.source});`)();
      const value = await run(JSON.parse(step.arg));
      reply = {
        id: step.id,
        ok: true,
        value: JSON.stringify(value === undefined ? null : value),
        errors: errors.splice(0),
      };
    } catch (error) {
      const text = error instanceof Error ? `${error.message}\n${error.stack ?? ""}` : String(error);
      reply = { id: step.id, ok: false, error: text.slice(0, 4000), errors: errors.splice(0) };
    }
    for (let attempt = 0; attempt < 5; attempt += 1) {
      try {
        await post("/result", reply);
        break;
      } catch {
        await pause(200);
      }
    }
  }
})().catch(() => undefined);
