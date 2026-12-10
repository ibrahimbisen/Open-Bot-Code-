const { app, BrowserWindow, ipcMain, nativeTheme, net, protocol } = require("electron");
const { mkdirSync, readFileSync, writeFileSync, appendFileSync, existsSync } = require("node:fs");
const { join, resolve, normalize, sep } = require("node:path");
const { pathToFileURL } = require("node:url");

function parseOptions(argv) {
  const options = {
    root: "",
    page: "index.html?mode=mock",
    drivers: [],
    inits: [],
    out: "",
    width: 1200,
    height: 820,
    timeout: 600,
    scale: 1,
    dark: false,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const key = argv[index];
    const value = argv[index + 1] ?? "";
    if (!key.startsWith("--")) continue;
    index += 1;
    if (key === "--root") options.root = value;
    else if (key === "--page") options.page = value;
    else if (key === "--driver") options.drivers.push(value);
    else if (key === "--init") options.inits.push(resolve(value));
    else if (key === "--out") options.out = value;
    else if (key === "--width") options.width = Number(value);
    else if (key === "--height") options.height = Number(value);
    else if (key === "--timeout") options.timeout = Number(value);
    else if (key === "--scale") options.scale = Number(value);
    else if (key === "--appearance") options.dark = value === "dark";
  }
  return options;
}

const separator = process.argv.indexOf("--");
const options = parseOptions(separator >= 0 ? process.argv.slice(separator + 1) : process.argv.slice(2));
if (!options.root || !options.out) {
  process.stderr.write(
    "usage: electron electron-host.cjs -- --root <dist> --out <dir> [--page <path?query>] [--driver <js>]...\n",
  );
  process.exit(2);
}
const root = resolve(options.root);
const outDir = resolve(options.out);
mkdirSync(outDir, { recursive: true });
const logFile = join(outDir, "runner.log");
writeFileSync(logFile, "");
const log = (text) => {
  const line = `${(performance.now() / 1000).toFixed(3)} ${text}\n`;
  appendFileSync(logFile, line);
  process.stderr.write(line);
};
const finish = (code) => {
  setTimeout(() => app.exit(code), 100);
};
const sanitize = (name) => {
  const cleaned = String(name).replace(/[^A-Za-z0-9._-]/g, "_");
  return cleaned.startsWith(".") ? `_${cleaned}` : cleaned;
};

app.commandLine.appendSwitch("lang", "en-US");
app.commandLine.appendSwitch("force-color-profile", "srgb");
app.setPath("userData", join(outDir, ".electron-user-data"));
protocol.registerSchemesAsPrivileged([
  {
    scheme: "tauri",
    privileges: {
      standard: true,
      secure: true,
      supportFetchAPI: true,
      corsEnabled: true,
      stream: true,
      codeCache: true,
    },
  },
]);
if (process.platform === "darwin") {
  try {
    app.setActivationPolicy("prohibited");
  } catch {}
}

app.whenReady().then(async () => {
  if (process.platform === "darwin" && app.dock) app.dock.hide();
  nativeTheme.themeSource = options.dark ? "dark" : "light";
  protocol.handle("tauri", (request) => {
    const url = new URL(request.url);
    let path = decodeURIComponent(url.pathname);
    if (!path || path === "/") path = "/index.html";
    const file = normalize(join(root, path));
    if (!file.startsWith(root + sep) || !existsSync(file)) {
      log(`404 ${request.url}`);
      return new Response("not found", { status: 404 });
    }
    return net.fetch(pathToFileURL(file).toString());
  });
  const window = new BrowserWindow({
    show: false,
    width: options.width,
    height: options.height,
    useContentSize: true,
    backgroundColor: "#00000000",
    webPreferences: {
      offscreen: { deviceScaleFactor: options.scale },
      preload: join(__dirname, "electron-preload.cjs"),
      contextIsolation: false,
      sandbox: false,
      backgroundThrottling: false,
      spellcheck: false,
      additionalArguments: options.inits.map((path) => `--codebot-runner-init=${path}`),
    },
  });
  window.webContents.setFrameRate(60);
  const contents = window.webContents;
  contents.on("console-message", (event) => {
    if (event.level === "error" || event.level === "warning") log(`[console.${event.level}] ${event.message}`);
  });
  contents.on("render-process-gone", (_event, details) => {
    log(`render process gone ${details.reason}`);
    finish(5);
  });
  contents.setWindowOpenHandler(({ url }) => {
    log(`window.open blocked ${url}`);
    return { action: "deny" };
  });
  contents.on("will-navigate", (event, url) => {
    if (!url.startsWith("tauri:")) {
      log(`navigation blocked ${url}`);
      event.preventDefault();
    }
  });
  ipcMain.handle("runner", async (_event, message) => {
    switch (message?.cmd) {
      case "log":
        log(`[page] ${message.text ?? ""}`);
        return true;
      case "write": {
        const name = sanitize(message.name ?? "out.json");
        writeFileSync(join(outDir, name), String(message.text ?? ""));
        return name;
      }
      case "snapshot": {
        const name = sanitize(message.name ?? "shot");
        const rect = message.rect
          ? {
              x: Math.round(message.rect.x),
              y: Math.round(message.rect.y),
              width: Math.round(message.rect.width),
              height: Math.round(message.rect.height),
            }
          : undefined;
        contents.invalidate();
        await new Promise((done) => setTimeout(done, 50));
        const image = await contents.capturePage(rect);
        const file = name.endsWith(".png") ? name : `${name}.png`;
        writeFileSync(join(outDir, file), image.toPNG());
        const size = image.getSize();
        return { file, width: size.width, height: size.height };
      }
      case "click": {
        const x = Math.round(message.x ?? 0);
        const y = Math.round(message.y ?? 0);
        contents.sendInputEvent({ type: "mouseMove", x, y });
        for (let count = 1; count <= Math.max(1, message.count ?? 1); count += 1) {
          contents.sendInputEvent({ type: "mouseDown", x, y, button: "left", clickCount: count });
          contents.sendInputEvent({ type: "mouseUp", x, y, button: "left", clickCount: count });
        }
        return true;
      }
      case "leave":
        contents.sendInputEvent({ type: "mouseMove", x: 1, y: options.height - 1 });
        return true;
      case "type": {
        for (const character of String(message.text ?? "")) {
          if (character === "\n" || character === "\t") {
            const keyCode = character === "\n" ? "Enter" : "Tab";
            contents.sendInputEvent({ type: "keyDown", keyCode });
            contents.sendInputEvent({ type: "char", keyCode: character === "\n" ? "\r" : "\t" });
            contents.sendInputEvent({ type: "keyUp", keyCode });
          } else {
            contents.sendInputEvent({ type: "keyDown", keyCode: character });
            contents.sendInputEvent({ type: "char", keyCode: character });
            contents.sendInputEvent({ type: "keyUp", keyCode: character });
          }
        }
        return true;
      }
      case "resize":
        window.setContentSize(Math.round(message.width ?? options.width), Math.round(message.height ?? options.height));
        return { width: message.width, height: message.height };
      case "appearance":
        nativeTheme.themeSource = message.dark === false ? "light" : "dark";
        await new Promise((done) => setTimeout(done, 100));
        return message.dark !== false;
      case "done":
        log(`done ${message.code ?? 0}`);
        finish(Number(message.code ?? 0));
        return true;
      default:
        throw new Error(`unknown command ${message?.cmd}`);
    }
  });
  let injected = false;
  contents.on("did-finish-load", async () => {
    log(`loaded ${contents.getURL()}`);
    if (injected) return;
    injected = true;
    for (const driver of options.drivers) {
      try {
        await contents.executeJavaScript(`${readFileSync(driver, "utf8")}\n;undefined`);
      } catch (error) {
        log(`driver error ${driver}: ${error?.stack ?? error}`);
      }
    }
  });
  setTimeout(() => {
    log(`timeout after ${options.timeout} s`);
    finish(3);
  }, options.timeout * 1000);
  const url = `tauri://localhost/${options.page}`;
  log(`loading ${url} size ${options.width}x${options.height} scale ${options.scale}`);
  await window.loadURL(url);
});
