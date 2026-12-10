(() => {
  const settings = JSON.parse(decodeURIComponent("__WALK_SETTINGS__"));
  const invoke = (command, args) => window.__TAURI__.core.invoke(command, args);
  const errorText = (error) => String(error?.message ?? error);
  window.__runnerErrors = [];
  const record = (kind, text) => {
    window.__runnerErrors.push({ kind, text: String(text).slice(0, 2000), at: performance.now() });
  };
  const describe = (value) => (value instanceof Error ? `${value.message}\n${value.stack ?? ""}` : String(value));
  window.addEventListener("error", (event) => record("error", event.error ? describe(event.error) : event.message));
  window.addEventListener("unhandledrejection", (event) => record("unhandledrejection", describe(event.reason)));
  const consoleError = console.error.bind(console);
  console.error = (...args) => {
    record("console.error", args.map((arg) => describe(arg)).join(" "));
    consoleError(...args);
  };
  const post = async (body) => {
    const response = await fetch(`${settings.origin}/call`, {
      method: "POST",
      headers: { "content-type": "application/json", "x-walk-token": settings.token },
      body: JSON.stringify(body),
    });
    if (!response.ok) throw new Error(`the harness answered ${response.status}`);
    return response.json();
  };
  const KEY_CODES = {
    a: 0,
    s: 1,
    d: 2,
    f: 3,
    h: 4,
    g: 5,
    z: 6,
    x: 7,
    c: 8,
    v: 9,
    b: 11,
    q: 12,
    w: 13,
    e: 14,
    r: 15,
    y: 16,
    t: 17,
    1: 18,
    2: 19,
    3: 20,
    4: 21,
    6: 22,
    5: 23,
    "=": 24,
    9: 25,
    7: 26,
    "-": 27,
    8: 28,
    0: 29,
    "]": 30,
    o: 31,
    u: 32,
    "[": 33,
    i: 34,
    p: 35,
    l: 37,
    j: 38,
    "'": 39,
    k: 40,
    ";": 41,
    "\\": 42,
    ",": 43,
    "/": 44,
    n: 45,
    m: 46,
    ".": 47,
    "\t": 48,
    " ": 49,
    "`": 50,
  };
  const SHIFTED = {
    "!": "1",
    "@": "2",
    "#": "3",
    $: "4",
    "%": "5",
    "^": "6",
    "&": "7",
    "*": "8",
    "(": "9",
    ")": "0",
    _: "-",
    "+": "=",
    "{": "[",
    "}": "]",
    "|": "\\",
    ":": ";",
    '"': "'",
    "<": ",",
    ">": ".",
    "?": "/",
    "~": "`",
  };
  const keyEvent = (char) => {
    if (char === "\n" || char === "\r") return { kind: "key", chars: "\r", code: 36 };
    const lower = char.toLowerCase();
    if (lower in KEY_CODES) {
      const shift = char !== lower;
      return { kind: "key", chars: char, code: KEY_CODES[lower], modifiers: shift ? ["shift"] : [] };
    }
    if (char in SHIFTED) return { kind: "key", chars: char, code: KEY_CODES[SHIFTED[char]], modifiers: ["shift"] };
    throw new Error(`no key for ${JSON.stringify(char)}`);
  };
  const input = async (events) => {
    for (let start = 0; start < events.length; start += 200)
      await invoke("shell_test_input", { events: events.slice(start, start + 200) });
  };
  const mouse = (phase, x, y) => ({ kind: "mouse", phase, x: Math.max(0, x), y: Math.max(0, y) });
  const missing = (error) => /not found|unknown command|not allowed/iu.test(errorText(error));
  window.__runner = {
    host: "tauri",
    walk: settings.walk,
    dropPaths: settings.dropPaths,
    pickColor: settings.pickColor,
    call: async (request) => {
      switch (request.cmd) {
        case "click": {
          const events = [mouse("move", request.x, request.y)];
          for (let count = 0; count < (request.count ?? 1); count += 1)
            events.push(mouse("down", request.x, request.y), mouse("up", request.x, request.y));
          await input(events);
          return { ok: true };
        }
        case "leave":
          await input([mouse("up", 1, Math.max(1, window.innerHeight - 1))]);
          return { ok: true };
        case "type":
          await input([...request.text].map(keyEvent));
          return { ok: true };
        case "snapshot":
          return invoke("shell_test_snapshot", { name: request.name });
        case "appearance":
          try {
            await invoke("shell_test_appearance", { dark: request.dark });
            return { ok: true };
          } catch (error) {
            if (missing(error)) return { unsupported: errorText(error) };
            throw error;
          }
        default:
          return post(request);
      }
    },
  };
})();
