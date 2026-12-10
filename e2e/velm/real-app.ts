import { spawn } from "node:child_process";
import { closeSync, copyFileSync, existsSync, mkdirSync, openSync, writeFileSync } from "node:fs";
import { chmod, mkdtemp, rm } from "node:fs/promises";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { type Browser, chromium, type Frame, type Page } from "playwright-core";
import { call } from "../harness/codebot";
import { ensureElectron } from "../harness/electron-dist";
import {
  appEnvironment,
  makeFolders,
  writeChildLauncher,
  writeCodexLauncher,
  writeProviderFakes,
} from "../harness/environment";
import { Inspector, waitForJson } from "../harness/inspector";
import { CARGO_TARGET, REPO } from "../harness/paths";
import { freePort } from "../harness/ports";
import { descendants, killTree, processTable } from "../harness/processes";
import { startEgressProxy } from "../mocks/egress-proxy";
import { classify } from "../perf/procs";
import { importSmallBoard } from "../perf/velm-board";
import {
  check,
  fullScreenCheck,
  fullScreenChecksOn,
  log,
  numbersOf,
  preferencesOf,
  results,
  sleep,
  text,
  topMemory,
  waitFor,
} from "./qa";

const APP_DIR = join(REPO, "out-velm-qa");
const OUT = process.argv[2] ?? join(REPO, ".codebot-build", "velm-qa", "run");
// velmd from the Velm clone's debug build: `QA_VELMD`, else the velm lane of `$OBC/tools/heavy.sh`, else the old place.
const VELMD_SOURCE =
  process.env.QA_VELMD ??
  (process.env.OBC
    ? join(process.env.OBC, "target", "velm", "debug", "velmd")
    : join(homedir(), "Developer", ".cargo-target-velm", "debug", "velmd"));
const CORE_SOURCE = process.env.QA_CORE ?? join(CARGO_TARGET, "debug", "codebot-core");
mkdirSync(OUT, { recursive: true });

function startHook(launcher: string, allowFullScreen: boolean): string {
  return `(() => {
  process.execPath = ${JSON.stringify(launcher)};
  const { app, BrowserWindow, Notification, session, shell } = require("electron");
  globalThis.__velmQa = { htmlFullScreen: [], windowFullScreen: [], external: [], permissions: {} };
  const qa = globalThis.__velmQa;
  // The real one, kept before the stub below: a window that still goes native full screen is taken out at once.
  const leaveFullScreen = BrowserWindow.prototype.setFullScreen;
  try { shell.openExternal = async (url) => { qa.external.push(String(url)); }; } catch {}
  // Every permission question the app's own handlers answer (session-configuration.ts), counted by kind, name,
  // requesting page and answer: Chromium's Local Network Access asks before a page reaches a loopback address.
  const note = (kind, permission, url, mainFrame, answer) => {
    let page = String(url ?? "");
    try { const parsed = new URL(page); page = parsed.protocol + "//" + parsed.host + parsed.pathname; } catch {}
    const key = [kind, permission, page, mainFrame === undefined ? "" : mainFrame ? "main" : "sub", answer].join(" ");
    qa.permissions[key] = (qa.permissions[key] ?? 0) + 1;
  };
  // Without QA_FULLSCREEN=1 no page gets full screen: Electron asks for it as the "fullscreen" permission, and this
  // answers no before the app's own handler is asked (and when the app sets none). requestFullscreen then rejects.
  const allowFullScreen = ${JSON.stringify(allowFullScreen)};
  const refuseFullScreen = (permission, callback, details) => {
    if (allowFullScreen || permission !== "fullscreen") return false;
    note("request", permission, details?.requestingUrl, details?.isMainFrame, "refused-by-qa");
    callback(false);
    return true;
  };
  app.whenReady().then(() => {
    const target = session.defaultSession;
    const setRequest = target.setPermissionRequestHandler.bind(target);
    const setCheck = target.setPermissionCheckHandler.bind(target);
    setRequest((contents, permission, callback, details) => {
      if (!refuseFullScreen(permission, callback, details)) callback(true);
    });
    target.setPermissionRequestHandler = (handler) => setRequest((contents, permission, callback, details) => {
      if (refuseFullScreen(permission, callback, details)) return;
      if (!handler) return callback(true);
      handler(contents, permission, (granted) => { note("request", permission, details?.requestingUrl, details?.isMainFrame, granted); callback(granted); }, details);
    });
    target.setPermissionCheckHandler = (handler) => setCheck(handler && ((contents, permission, origin, details) => {
      const granted = handler(contents, permission, origin, details);
      note("check", permission, details?.requestingUrl ?? origin, details?.isMainFrame, granted);
      return granted;
    }));
  });
  const hide = (window) => {
    try { window.setOpacity(0); } catch {}
    try { window.setIgnoreMouseEvents(true); } catch {}
    try { window.setSkipTaskbar(true); } catch {}
    try { window.setFocusable(false); } catch {}
    try { window.setFullScreenable(false); } catch {}
    window.on("enter-full-screen", () => {
      qa.windowFullScreen.push("enter");
      try { leaveFullScreen.call(window, false); } catch {}
    });
    try {
      window.webContents.on("enter-html-full-screen", () => qa.htmlFullScreen.push("enter"));
      window.webContents.on("leave-html-full-screen", () => qa.htmlFullScreen.push("leave"));
    } catch {}
  };
  try {
    const showInactive = BrowserWindow.prototype.showInactive;
    BrowserWindow.prototype.show = function () { showInactive.call(this); };
    BrowserWindow.prototype.focus = function () {};
    BrowserWindow.prototype.moveTop = function () {};
    BrowserWindow.prototype.setFullScreen = function (flag) { qa.windowFullScreen.push("js:" + flag); };
  } catch {}
  try { app.focus = () => {}; } catch {}
  try { Notification.prototype.show = function () {}; } catch {}
  app.on("browser-window-created", (_event, window) => hide(window));
  if (process.platform === "darwin" && app.dock) {
    try { app.dock.show = () => Promise.resolve(); } catch {}
    try { app.dock.bounce = () => 0; } catch {}
    app.whenReady().then(() => app.dock.hide());
  }
  return true;
})()`;
}

function isMain(url: string): boolean {
  if (!url.startsWith("codebot-app://app")) return false;
  const path = new URL(url).pathname;
  return path === "/" || path === "/index.html";
}

async function mainPage(browser: Browser): Promise<Page> {
  const found = await waitFor(
    "main page",
    async () => {
      for (const context of browser.contexts()) {
        for (const page of context.pages()) {
          if (!isMain(page.url())) continue;
          const ready = await page.evaluate(() => typeof window.codebot === "object").catch(() => false);
          if (ready) return page;
        }
      }
      return null;
    },
    (page) => page !== null,
    60_000,
  ).catch((error: unknown) => {
    const seen = browser.contexts().flatMap((context) => context.pages().map((page) => page.url()));
    throw new Error(`${text(error)}; pages ${JSON.stringify(seen)}`);
  });
  if (!found) throw new Error("The main window did not become ready.");
  return found;
}

function velmShell(page: Page): Frame | null {
  return page.frames().find((frame) => frame.url().includes("/velm/boards.html")) ?? null;
}

async function velmState(page: Page) {
  const shell = velmShell(page);
  const outer = await page.evaluate(() => {
    const surface = document.querySelector(".velm-surface");
    const section = document.querySelector("section.velm-page");
    return {
      presenting: section?.hasAttribute("data-presenting") ?? false,
      fullscreen: document.fullscreenElement?.className ?? null,
      popover: surface?.getAttribute("popover") ?? null,
      popoverOpen: surface ? surface.matches(":popover-open") : false,
      activeIsFrame: document.activeElement?.classList.contains("velm-frame") ?? false,
      settingsOpen: document.querySelector(".settings-modal-tab-panel[data-tab='velm']") !== null,
      velmTabSelected: document.querySelector("[role='tab'][aria-selected='true']")?.textContent?.trim() ?? null,
    };
  });
  const inner = shell
    ? await shell
        .evaluate(() => ({
          presentingTab: document.documentElement.getAttribute("data-velm-presenting-tab"),
          dialogs: [...document.querySelectorAll("dialog[open], [role='dialog']")].map((node) =>
            (node.textContent ?? "").trim().slice(0, 80),
          ),
        }))
        .catch(() => null)
    : null;
  const boards = shell
    ? await Promise.all(
        shell.childFrames().map((frame) =>
          frame
            .evaluate(() => ({
              url: location.pathname + location.search,
              presenting: document.documentElement.hasAttribute("data-velm-presenting")
                ? true
                : (document.body?.className ?? ""),
              dialogs: [...document.querySelectorAll("dialog[open], [role='dialog'], [role='listbox']")].map((node) =>
                (node.textContent ?? "").trim().slice(0, 80),
              ),
              canvas: document.querySelectorAll("canvas").length,
            }))
            .catch(() => null),
        ),
      )
    : [];
  return { outer, inner, boards };
}

async function memoryPoint(mainPid: number) {
  const readings: Record<string, number>[] = [];
  for (let index = 0; index < 3; index += 1) {
    const table = processTable();
    const tree = [mainPid, ...descendants(mainPid, table).map((row) => row.pid)];
    const commands = new Map(table.map((row) => [row.pid, row.command]));
    const memory = await topMemory();
    const byKind: Record<string, number> = {};
    let total = 0;
    for (const pid of tree) {
      const command = commands.get(pid) ?? "";
      if (/fake-codex\.cjs/u.test(command)) continue;
      const kind = classify(command);
      const bytes = memory.get(pid) ?? 0;
      byKind[kind] = (byKind[kind] ?? 0) + bytes;
      total += bytes;
    }
    byKind.total = total;
    readings.push(byKind);
    if (index < 2) await sleep(2_000);
  }
  const median = (key: string) => {
    const values = readings.map((entry) => entry[key] ?? 0).sort((a, b) => a - b);
    return Math.round((values[1] ?? 0) / 1048576);
  };
  return {
    totalMiB: median("total"),
    gpuMiB: median("electron-gpu-process"),
    rendererMiB: median("electron-renderer"),
    mainMiB: median("electron-main"),
    velmdMiB: median("velmd"),
    coreMiB: median("rust:codebot-core"),
  };
}

const FRAME_CLOCK = `(() => {
  if (Array.isArray(window.__qaFrames)) return true;
  const context = window.GPUCanvasContext;
  if (typeof context !== "function") return false;
  const original = context.prototype.getCurrentTexture;
  const frames = [];
  window.__qaFrames = frames;
  context.prototype.getCurrentTexture = function (...args) {
    frames.push(performance.timeOrigin + performance.now());
    return original.apply(this, args);
  };
  return true;
})()`;

async function installFrameClock(page: Page) {
  const shell = velmShell(page);
  if (!shell) throw new Error("no Velm shell frame");
  let count = 0;
  for (const frame of shell.childFrames()) {
    const ok = await frame.evaluate(FRAME_CLOCK).catch(() => false);
    if (ok === true) count += 1;
  }
  return count;
}

async function frameTimes(page: Page): Promise<number[]> {
  const shell = velmShell(page);
  if (!shell) return [];
  const all = await Promise.all(
    shell.childFrames().map((frame) =>
      frame
        .evaluate("JSON.stringify(window.__qaFrames ?? [])")
        .then((json) => (typeof json === "string" ? numbersOf(json) : []))
        .catch((): number[] => []),
    ),
  );
  return all.flat().sort((a, b) => a - b);
}

async function mainEval(port: number, expression: string): Promise<string> {
  const inspector = await Inspector.connect(port, 10_000, () => true);
  try {
    const value = await inspector.evaluate(expression);
    return typeof value === "string" ? value : JSON.stringify(value ?? null);
  } finally {
    inspector.close();
  }
}

interface QaState {
  htmlFullScreen: string[];
  windowFullScreen: string[];
  /** `"<request|check> <permission> <page> <main|sub> <answer>"` -> how many times. */
  permissions: Record<string, number>;
}

function stringsOf(value: string[] | undefined): string[] {
  return Array.isArray(value) ? value.filter((entry) => typeof entry === "string") : [];
}

async function readQa(port: number): Promise<QaState> {
  const parsed = JSON.parse(await mainEval(port, "JSON.stringify(globalThis.__velmQa ?? {})"));
  const permissions: Record<string, number> = {};
  for (const [key, count] of Object.entries(parsed?.permissions ?? {})) {
    if (typeof count === "number") permissions[key] = count;
  }
  return {
    htmlFullScreen: stringsOf(parsed?.htmlFullScreen),
    windowFullScreen: stringsOf(parsed?.windowFullScreen),
    permissions,
  };
}

/** Chromium's names for Local Network Access (Electron 45 / Chromium 142: `local-network-access`). */
const LOCAL_NETWORK = /local-network|loopback-network/u;

async function run(): Promise<void> {
  if (!existsSync(APP_DIR)) throw new Error(`${APP_DIR} is missing; build first.`);
  const electron = await ensureElectron();
  const root = await mkdtemp(join(tmpdir(), "codebot-velm-qa-"));
  const folders = await makeFolders(root);
  const egress = await startEgressProxy();
  const codexLog = join(root, "codex.jsonl");
  writeFileSync(codexLog, "");
  const velmd = join(root, "velmd");
  copyFileSync(VELMD_SOURCE, velmd);
  await chmod(velmd, 0o755);
  const core = join(root, "codebot-core");
  copyFileSync(CORE_SOURCE, core);
  await chmod(core, 0o755);
  const env = appEnvironment({
    folders,
    profile: {
      name: "velm-qa",
      owner: "rev-vobc",
      flags: { CODEBOT_RUST_CORE: "1", CODEBOT_VELM: "1" },
      sidecars: [],
      note: "",
    },
    binaryOverrides: { CODEBOT_RUST_CORE_BIN: core, CODEBOT_VELMD_PATH: velmd },
    rendererUrl: "",
    codexLauncher: await writeCodexLauncher(folders),
    codexLog,
    providers: await writeProviderFakes(folders, { claude: join(root, "claude.jsonl"), acp: join(root, "acp.jsonl") }),
    proxyUrl: egress.origin,
  });
  delete env.ELECTRON_RENDERER_URL;
  const launcher = await writeChildLauncher(folders, electron, egress.origin);
  const cdpPort = await freePort();
  const inspectorPort = await freePort();
  const logPath = join(OUT, "electron.log");
  const logFd = openSync(logPath, "w");
  const child = spawn(
    electron,
    [
      APP_DIR,
      `--user-data-dir=${folders.profile}`,
      "--use-mock-keychain",
      `--remote-debugging-port=${cdpPort}`,
      `--inspect-brk=127.0.0.1:${inspectorPort}`,
      `--proxy-server=${egress.origin}`,
    ],
    { env, stdio: ["ignore", logFd, logFd], detached: true },
  );
  let running = true;
  child.on("exit", () => {
    running = false;
  });
  const pid = child.pid ?? -1;
  let browser: Browser | null = null;
  try {
    const inspector = await Inspector.connect(inspectorPort, 120_000, () => running);
    await inspector.send("Runtime.enable");
    await inspector.runWithStartHook(120_000, async () => {
      await inspector.evaluate(startHook(launcher, fullScreenChecksOn()), false);
    });
    inspector.close();
    const targets = await waitFor(
      "main window target",
      () =>
        waitForJson<Array<{ type?: string; url?: string }>>(
          `http://127.0.0.1:${cdpPort}/json/list`,
          5_000,
          () => running,
        ),
      (list) => list.some((target) => target.type === "page" && isMain(target.url ?? "")),
      120_000,
    );
    log(
      `targets: ${targets
        .map((target) => `${target.type} ${target.url}`)
        .join(" | ")
        .slice(0, 400)}`,
    );
    browser = await chromium.connectOverCDP(`http://127.0.0.1:${cdpPort}`, { timeout: 60_000 });
    let page = await mainPage(browser);
    await call(page, "saveSetup", { preferredProvider: "codex", preferredModel: "gpt-5.5" });
    await page.reload();
    page = await mainPage(browser);
    await sleep(2_000);
    await page.screenshot({ path: join(OUT, "00-start.png") });

    await check("7a: Velm tab in the settings page starts Velm in the background and shows its settings", async () => {
      await page.locator("body").focus();
      await page.keyboard.press("Meta+Comma");
      const tab = page.getByRole("tab", { name: "Velm", exact: true });
      await tab.waitFor({ timeout: 30_000 });
      await tab.click();
      const starting = await page
        .getByText("Starting Velm to read its settings")
        .isVisible()
        .catch(() => false);
      const snap = page.getByRole("switch", { name: "Snap to grid" });
      await snap.waitFor({ timeout: 120_000 });
      const labels = await page
        .getByRole("switch")
        .evaluateAll((nodes) => nodes.map((node) => node.getAttribute("aria-label") ?? node.id));
      const names = await page.locator(".settings-modal-tab-panel[data-tab='velm'] .ui-switch-label").allTextContents();
      await page.screenshot({ path: join(OUT, "01-settings-velm.png") });
      if (!names.includes("Align objects") || !names.includes("Fetch link previews")) {
        throw new Error(`rows ${JSON.stringify(names)}`);
      }
      return { startingShown: starting, rows: names, switches: labels.length };
    });

    const info = await call<{ url: string; token: string }>(page, "velm.connectInfo");
    const api = new URL(info.url).origin;
    const prefs = async () => {
      const response = await fetch(`${api}/api/v1/preferences`, { headers: { authorization: `Bearer ${info.token}` } });
      return preferencesOf(await response.text());
    };

    await check("7a: a switch in OBC changes velmd's preference through Velm, and back", async () => {
      const before = await prefs();
      const snap = page.getByRole("switch", { name: "Snap to grid" });
      const label = page.locator(".settings-modal-tab-panel[data-tab='velm'] label", { hasText: "Snap to grid" });
      const was = await snap.isChecked();
      if (was !== before.snapToGrid) throw new Error(`switch ${was} but velmd ${before.snapToGrid}`);
      await label.click();
      await waitFor("velmd has the new value", prefs, (value) => value.snapToGrid === !was);
      await waitFor(
        "switch settled",
        async () => ({ checked: await snap.isChecked(), enabled: await snap.isEnabled() }),
        (v) => v.checked === !was && v.enabled,
      );
      await label.click();
      await waitFor("velmd back", prefs, (value) => value.snapToGrid === was);
      await waitFor(
        "switch back",
        async () => ({ checked: await snap.isChecked(), enabled: await snap.isEnabled() }),
        (v) => v.checked === was && v.enabled,
      );
      return { before, after: await prefs() };
    });

    const board = await importSmallBoard(api, info.token);
    await check("deep link: velm.openBoard opens the Velm tab with the board", async () => {
      await call(page, "velm.openBoard", { id: board.id });
      const state = await waitFor(
        "board frame with a canvas",
        () => velmState(page),
        (value) => value.boards.some((entry) => entry !== null && entry.canvas > 0) && !value.outer.settingsOpen,
        90_000,
      );
      await page.screenshot({ path: join(OUT, "02-board.png") });
      return state;
    });

    // Right after the board opens: the later presentation checks can leave the window stuck in full screen.
    await check(
      "Local Network Access: the Velm page under codebot-app:// reaches velmd on loopback, never refused",
      async () => {
        const shell = velmShell(page);
        if (!shell) throw new Error("no Velm page");
        const origin = await shell.evaluate(() => location.origin);
        if (origin !== "codebot-app://app")
          throw new Error(`the Velm page is served from ${origin}, not the app's origin`);
        // A call the page makes now, as the board's own calls do (embed.js adds the token to every API call).
        const reached = await shell.evaluate(async (base) => {
          const response = await fetch(`${base}/api/v1/boards`, { cache: "no-store" });
          return { url: base, status: response.status };
        }, api);
        if (!/^http:\/\/127\.0\.0\.1:\d+$/u.test(reached.url) || reached.status !== 200) {
          throw new Error(JSON.stringify(reached));
        }
        // Read after the call, so its question (if Chromium asks one) is counted.
        const qa = await readQa(inspectorPort);
        const local = Object.entries(qa.permissions).filter(([key]) => LOCAL_NETWORK.test(key));
        const refused = local.filter(([key]) => key.endsWith(" false"));
        if (refused.length > 0) throw new Error(JSON.stringify({ refused, local }));
        return {
          origin,
          reached,
          localNetwork: local.length > 0 ? local : "no Local Network Access question was asked",
          questions: qa.permissions,
        };
      },
    );

    await check(
      "memory: Velm tab visible, hidden 30 s, shown again; frames stop while hidden and come back at once",
      async () => {
        await sleep(30_000);
        const visible = await memoryPoint(pid);
        const clocks = await installFrameClock(page);
        const back = page.locator("section.velm-page").getByRole("button", { name: "Back", exact: true });
        if ((await back.count()) > 0) await back.first().click();
        else {
          await page.evaluate(() => {
            const active = document.activeElement;
            if (active instanceof HTMLElement) active.blur();
            document.querySelector<HTMLElement>(".velm-page h2")?.focus();
          });
          await page.keyboard.press("Escape");
        }
        const hiddenAt = await page.evaluate(() => performance.timeOrigin + performance.now());
        await waitFor(
          "Velm stage hidden",
          () => page.evaluate(() => document.querySelector(".velm-stage")?.hasAttribute("data-hidden") ?? false),
          (value) => value,
          10_000,
        );
        await sleep(30_000);
        const hidden = await memoryPoint(pid);
        const whileHidden = (await frameTimes(page)).filter((at) => at > hiddenAt + 1_000).length;
        const shownAt = await page.evaluate(`(() => {
          const stage = document.querySelector(".velm-stage");
          if (stage) {
            new MutationObserver(() => {
              if (!stage.hasAttribute("data-hidden") && window.__qaShown === undefined) {
                window.__qaShown = performance.timeOrigin + performance.now();
              }
            }).observe(stage, { attributes: true, attributeFilter: ["data-hidden"] });
          }
          return performance.timeOrigin + performance.now();
        })()`);
        await call(page, "velm.openBoard", { id: board.id });
        const firstFrame = await waitFor(
          "a board frame after showing",
          async () => {
            const at = await page.evaluate("window.__qaShown ?? null");
            const shown = typeof at === "number" ? at : null;
            const since = shown ?? (typeof shownAt === "number" ? shownAt : 0);
            const frames = (await frameTimes(page)).filter((time) => time > since);
            return { shown, first: frames[0] ?? null };
          },
          (value) => value.shown !== null && value.first !== null,
          10_000,
        );
        await sleep(30_000);
        const again = await memoryPoint(pid);
        return {
          clocks,
          visible,
          hidden,
          again,
          framesWhileHidden: whileHidden,
          firstFrameAfterShowMs: Math.round((firstFrame.first ?? 0) - (firstFrame.shown ?? 0)),
        };
      },
    );

    const focusBoard = async () => {
      const frame = page.locator("iframe.velm-frame");
      const box = await frame.boundingBox();
      if (!box) throw new Error("no Velm frame box");
      await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
      await waitFor(
        "focus in Velm",
        () => velmState(page),
        (value) => value.outer.activeIsFrame,
        5_000,
      );
    };

    await check("7e: ⌘K in the focused Velm frame opens Velm's palette, not OBC's search", async () => {
      await focusBoard();
      await page.keyboard.press("Meta+KeyK");
      const state = await waitFor(
        "Velm palette",
        () => velmState(page),
        (value) =>
          (value.inner?.dialogs.length ?? 0) > 0 || value.boards.some((entry) => (entry?.dialogs.length ?? 0) > 0),
        10_000,
      );
      const obcSearch = await page.getByRole("dialog").count();
      await page.screenshot({ path: join(OUT, "03-palette.png") });
      await page.keyboard.press("Escape");
      return { state, obcDialogs: obcSearch };
    });

    await check("7e: ⌘, in the focused Velm frame opens OBC's settings at Velm", async () => {
      await focusBoard();
      await page.keyboard.press("Meta+Comma");
      const state = await waitFor(
        "settings at Velm",
        () => velmState(page),
        (value) => value.outer.settingsOpen,
        10_000,
      );
      await page.keyboard.press("Escape");
      await waitFor(
        "settings closed",
        () => velmState(page),
        (value) => !value.outer.settingsOpen,
        10_000,
      ).catch(() => undefined);
      return state.outer;
    });

    const backToBoard = async () => {
      await call(page, "velm.openBoard", { id: board.id });
      await waitFor(
        "Velm tab in front",
        () => velmState(page),
        (value) => !value.outer.settingsOpen,
        20_000,
      );
      await sleep(500);
    };

    await check("7e: the app menu's Settings item while Velm has focus opens the Velm section", async () => {
      await backToBoard();
      await focusBoard();
      const fired = await mainEval(
        inspectorPort,
        `(() => { const { Menu, BrowserWindow } = require("electron");
          const items = Menu.getApplicationMenu().items.flatMap((item) => item.submenu ? item.submenu.items : []);
          const item = items.find((entry) => entry.accelerator === "CommandOrControl+,");
          const window = BrowserWindow.getAllWindows().find((entry) => entry.webContents.getURL().startsWith("codebot-app://app/index.html"));
          if (!item || !window) return false;
          item.click(undefined, window, window.webContents);
          return true; })()`,
      );
      const state = await waitFor(
        "settings at Velm",
        () => velmState(page),
        (value) => value.outer.settingsOpen,
        10_000,
      );
      return { fired, selected: state.outer.velmTabSelected };
    });

    await check("a frame drawn on the board with the frame tool (F), so it can be presented", async () => {
      await backToBoard();
      await focusBoard();
      const frame = page.locator("iframe.velm-frame");
      const box = await frame.boundingBox();
      if (!box) throw new Error("no Velm frame box");
      await page.keyboard.press("KeyF");
      await sleep(300);
      const from = { x: box.x + box.width * 0.3, y: box.y + box.height * 0.3 };
      const to = { x: box.x + box.width * 0.65, y: box.y + box.height * 0.65 };
      await page.mouse.move(from.x, from.y);
      await page.mouse.down();
      for (let step = 1; step <= 10; step += 1) {
        await page.mouse.move(from.x + ((to.x - from.x) * step) / 10, from.y + ((to.y - from.y) * step) / 10);
      }
      await page.mouse.up();
      await sleep(500);
      await page.keyboard.press("KeyV");
      await page.keyboard.press("Escape");
      await sleep(500);
      await page.screenshot({ path: join(OUT, "03b-frame.png") });
      return null;
    });

    await fullScreenCheck(
      "7b: ⇧⌘P presents in real HTML full screen; Esc gives the window back and ends Velm's presentation",
      async () => {
        await backToBoard();
        await focusBoard();
        await page.keyboard.press("Meta+Shift+KeyP");
        const on = await waitFor(
          "presenting in full screen",
          () => velmState(page),
          (value) => value.outer.presenting && value.outer.fullscreen !== null,
          15_000,
        );
        const qa = await readQa(inspectorPort);
        await page.screenshot({ path: join(OUT, "04-presenting.png") });
        await page.keyboard.press("Escape");
        const off = await waitFor(
          "presentation over",
          () => velmState(page),
          (value) => !value.outer.presenting && value.outer.fullscreen === null && !value.inner?.presentingTab,
          15_000,
        );
        return { on: on.outer, velmOn: on.inner?.presentingTab, main: qa, off: off.outer };
      },
    );

    await fullScreenCheck(
      "7b: leaving full screen by the window (exitFullscreen) ends Velm's presentation",
      async () => {
        await focusBoard();
        await page.keyboard.press("Meta+Shift+KeyP");
        await waitFor(
          "presenting",
          () => velmState(page),
          (value) => value.outer.presenting && value.outer.fullscreen !== null,
          15_000,
        );
        // Not awaited in the page: when the window's full screen is stuck, exitFullscreen() never settles.
        await page.evaluate(() => {
          void document.exitFullscreen().catch(() => undefined);
        });
        const off = await waitFor(
          "presentation over",
          () => velmState(page),
          (value) => !value.outer.presenting && !value.inner?.presentingTab,
          15_000,
        );
        return off.outer;
      },
    );

    await fullScreenCheck("7c: the header menu lists Velm's commands; Presentation mode presents", async () => {
      const menu = page.getByRole("button", { name: "Velm commands" });
      await menu.click();
      const items = await page.getByRole("menuitem").allTextContents();
      await page.screenshot({ path: join(OUT, "05-menu.png") });
      await page.getByRole("menuitem", { name: "Presentation mode" }).click();
      const on = await waitFor(
        "presenting",
        () => velmState(page),
        (value) => value.outer.presenting,
        15_000,
      );
      await page.keyboard.press("Escape");
      await waitFor(
        "over",
        () => velmState(page),
        (value) => !value.outer.presenting && !value.inner?.presentingTab,
        15_000,
      );
      return { items, fullscreen: on.outer.fullscreen, popover: on.outer.popoverOpen };
    });

    await fullScreenCheck("7c: Keyboard shortcuts, About Velm and Commands open in Velm", async () => {
      const seen: { label: string; dialogs: (string[] | undefined)[]; focus: boolean }[] = [];
      for (const [label, needle] of [
        ["Keyboard shortcuts", "shortcut"],
        ["About Velm", "Velm"],
        ["Commands", ""],
      ] as const) {
        await page.getByRole("button", { name: "Velm commands" }).click();
        await page.getByRole("menuitem", { name: label, exact: true }).click();
        const state = await waitFor(
          label,
          () => velmState(page),
          (value) =>
            [...(value.inner?.dialogs ?? []), ...value.boards.flatMap((entry) => entry?.dialogs ?? [])].some((line) =>
              line.toLowerCase().includes(needle.toLowerCase()),
            ),
          10_000,
        );
        seen.push({
          label,
          dialogs: [state.inner?.dialogs, ...state.boards.map((entry) => entry?.dialogs)],
          focus: state.outer.activeIsFrame,
        });
        await page.screenshot({ path: join(OUT, `06-${label.replaceAll(" ", "-")}.png`) });
        await page.keyboard.press("Escape");
        await sleep(400);
      }
      return seen;
    });

    await fullScreenCheck("7c: Documentation opens Velm's documents", async () => {
      await page.getByRole("button", { name: "Velm commands" }).click();
      await page.getByRole("menuitem", { name: "Documentation" }).click();
      const state = await waitFor(
        "documentation",
        () => velmState(page),
        (value) => value.boards.some((entry) => entry?.dialogs.some((line) => line.startsWith("Documentation"))),
        10_000,
      );
      await page.keyboard.press("Escape");
      await sleep(400);
      return state.boards.map((entry) => entry?.dialogs);
    });

    await fullScreenCheck("7c: Velm settings from the menu opens OBC's settings at Velm", async () => {
      await page.getByRole("button", { name: "Velm commands" }).click();
      await page.getByRole("menuitem", { name: "Velm settings" }).click();
      const state = await waitFor(
        "settings at Velm",
        () => velmState(page),
        (value) => value.outer.settingsOpen,
        10_000,
      );
      return state.outer.velmTabSelected;
    });

    await fullScreenCheck("7b: hiding the Velm tab while presenting ends the presentation", async () => {
      await backToBoard();
      await focusBoard();
      await page.keyboard.press("Meta+Shift+KeyP");
      await waitFor(
        "presenting",
        () => velmState(page),
        (value) => value.outer.presenting,
        15_000,
      );
      await mainEval(
        inspectorPort,
        `(() => { const { Menu, BrowserWindow } = require("electron");
          const items = Menu.getApplicationMenu().items.flatMap((item) => item.submenu ? item.submenu.items : []);
          const item = items.find((entry) => entry.accelerator === "CommandOrControl+,");
          const window = BrowserWindow.getAllWindows().find((entry) => entry.webContents.getURL().startsWith("codebot-app://app/index.html"));
          item.click(undefined, window, window.webContents);
          return true; })()`,
      );
      const off = await waitFor(
        "ended",
        () => velmState(page),
        (value) => !value.outer.presenting && value.outer.fullscreen === null && !value.inner?.presentingTab,
        15_000,
      );
      return off.outer;
    });

    await check("safety: the native window never went full screen", async () => {
      const qa = await readQa(inspectorPort);
      if (qa.windowFullScreen.some((entry) => entry === "enter")) throw new Error(JSON.stringify(qa));
      // Without QA_FULLSCREEN=1 no page may even have had full screen, and none was granted.
      const granted = Object.keys(qa.permissions).filter((key) => /^request fullscreen .* true$/u.test(key));
      if (!fullScreenChecksOn() && (qa.htmlFullScreen.length > 0 || granted.length > 0)) {
        throw new Error(JSON.stringify({ htmlFullScreen: qa.htmlFullScreen, granted }));
      }
      return { ...qa, fullScreenChecks: fullScreenChecksOn() ? "on" : "off (QA_FULLSCREEN=1 runs them)" };
    });
  } finally {
    await browser?.close().catch(() => undefined);
    const tree = [pid, ...descendants(pid, processTable()).map((row) => row.pid)];
    try {
      const inspector = await Inspector.connect(inspectorPort, 5_000, () => running);
      await inspector
        .evaluate(
          `(() => { const electron = require("electron"); setTimeout(() => electron.app.quit(), 0); return true; })()`,
        )
        .catch(() => undefined);
      inspector.close();
    } catch {}
    for (let index = 0; index < 40 && running; index += 1) await sleep(250);
    try {
      process.kill(-pid, "SIGKILL");
    } catch {}
    killTree(
      processTable().filter((row) => tree.includes(row.pid)),
      "SIGKILL",
    );
    closeSync(logFd);
    await egress.close().catch(() => undefined);
    await rm(root, { recursive: true, force: true, maxRetries: 3 }).catch(() => undefined);
  }
}

try {
  await run();
} catch (error) {
  results.push({ name: "driver", ok: false, detail: text(error) });
  log(`DRIVER ERROR ${text(error)}`);
}
writeFileSync(join(OUT, "results.json"), `${JSON.stringify(results, null, 2)}\n`);
log(`done: ${results.filter((entry) => entry.ok).length}/${results.length} passed`);
process.exit(0);
