import assert from "node:assert/strict";
import { type ChildProcess, spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { createWriteStream, existsSync, readFileSync } from "node:fs";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createCodeBotLogger } from "@codebot/logging";
import type { Page } from "playwright-core";
import { closeBlockingDialogs, dismissToasts } from "./app-e2e-support";
import { FAKE_CODEX_MODEL, writeFakeCodex } from "./dev-automation/bench-fake-codex";
import { connectToDevApp } from "./dev-automation/cdp-client";
import { findAvailablePort } from "./dev-services";

const ROOT = resolve(import.meta.dirname, "..");
const START_TIMEOUT_MS = 240_000;
const option = (name: string) => process.argv.find((arg) => arg.startsWith(`--${name}=`))?.slice(name.length + 3);
const parts = option("parts") ?? "1,turns,channels";
const keep = process.argv.includes("--keep");
const coreBinary =
  process.env.CODEBOT_RUST_CORE_BIN ??
  join(
    process.env.CARGO_TARGET_DIR ?? join(ROOT, "target"),
    "debug",
    process.platform === "win32" ? "codebot-core.exe" : "codebot-core",
  );
assert.ok(
  existsSync(coreBinary),
  `No sidecar at ${coreBinary}: run cargo build -p codebot-core (or set CODEBOT_RUST_CORE_BIN).`,
);

const work = await mkdtemp(join(tmpdir(), "codebot-rust-smoke-"));
const profile = join(work, "profile");
const folder = join(work, "workspace");
const logPath = join(work, "app.log");
await mkdir(profile, { recursive: true });
await mkdir(folder, { recursive: true });
const fake = await writeFakeCodex(join(work, "fake-codex"), {
  deltaMs: 60,
  deltas: 8,
  reasoning: true,
  commands: true,
});
const configFolder = join(ROOT, "node_modules", ".cache", `codebot-rust-smoke-${process.pid}`);
await mkdir(configFolder, { recursive: true });
const config = join(configFolder, "electron.vite.smoke.config.ts");
await writeFile(
  config,
  [
    `import base from ${JSON.stringify(join(ROOT, "electron.vite.config.ts"))};`,
    "const config = base as Record<string, { build?: Record<string, unknown> }>;",
    "export default {",
    "  ...config,",
    "  main: { ...config.main, build: { ...config.main?.build, watch: null } },",
    "  preload: { ...config.preload, build: { ...config.preload?.build, watch: null } },",
    "};",
    "",
  ].join("\n"),
);
const outDir = `out-dev-rust-smoke-${process.pid}`;
const used = new Set<number>();
const rendererPort = await findAvailablePort(5_390, used);
used.add(rendererPort);
const debugPort = await findAvailablePort(9_390, used);

function startApp(): ChildProcess {
  const { ELECTRON_RUN_AS_NODE: _asNode, ...inherited } = process.env;
  const app = spawn(
    join(ROOT, "node_modules", ".bin", process.platform === "win32" ? "electron-vite.cmd" : "electron-vite"),
    [
      "dev",
      "--config",
      config,
      "--outDir",
      outDir,
      "--entry",
      join(outDir, "main", "start.js"),
      "--",
      `--user-data-dir=${profile}`,
      "--use-mock-keychain",
    ],
    {
      cwd: ROOT,
      detached: process.platform !== "win32",
      env: {
        ...inherited,
        ...fake.environment,
        CODEBOT_APP_VARIANT: "dev",
        CODEBOT_DEV_PROFILE: "app",
        CODEBOT_DEV_INSTANCE_ID: `rust-smoke-${process.pid}`,
        CODEBOT_DEV_RENDERER_PORT: String(rendererPort),
        CODEBOT_DEV_REMOTE_DEBUGGING_PORT: String(debugPort),
        CODEBOT_DEV_REMOTE_ROLE: "none",
        CODEBOT_DEV_WINDOW_FOCUS: "background",
        CODEBOT_RUST_CORE: "1",
        CODEBOT_RUST_CORE_BIN: coreBinary,
        CODEBOT_RUST_RUNTIME: parts,
      },
      stdio: ["ignore", "pipe", "pipe"],
    },
  );
  const log = createWriteStream(logPath);
  app.stdout?.pipe(log);
  app.stderr?.pipe(log);
  return app;
}

function stopApp(app: ChildProcess): void {
  if (app.exitCode !== null || app.pid === undefined) return;
  try {
    if (process.platform === "win32") spawn("taskkill", ["/pid", String(app.pid), "/T", "/F"]);
    else process.kill(-app.pid, "SIGTERM");
  } catch {
    app.kill("SIGTERM");
  }
}

async function until<T>(
  label: string,
  read: () => Promise<T>,
  ready: (value: T) => boolean,
  timeoutMs = START_TIMEOUT_MS,
): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  let last = "no answer";
  for (;;) {
    const value = await read().catch((error: unknown) => {
      last = error instanceof Error ? error.message : String(error);
      return undefined;
    });
    if (value !== undefined && ready(value)) return value;
    if (app.exitCode !== null) throw new Error(`The dev app exited (${app.exitCode}) while waiting for ${label}.`);
    if (Date.now() > deadline) throw new Error(`Timed out: ${label}. Last: ${last}`);
    await new Promise((done) => setTimeout(done, 1_000));
  }
}

const appLog = () => (existsSync(logPath) ? readFileSync(logPath, "utf8") : "");
const fromAgent = (message: { author: string }) => message.author !== "user" && message.author !== "system";
const app = startApp();
for (const signal of ["SIGINT", "SIGTERM"] as const) {
  process.once(signal, () => {
    stopApp(app);
    process.exit(130);
  });
}
let passed = false;
try {
  await until(
    "the debugger of the dev app",
    async () => (await fetch(`http://127.0.0.1:${debugPort}/json/version`)).ok,
    Boolean,
  );
  const session = await until(
    "the renderer of the dev app",
    () =>
      connectToDevApp(debugPort, createCodeBotLogger("rust-runtime-smoke"), {
        expectedRendererPort: rendererPort,
        ownerPid: app.pid,
      }),
    Boolean,
  );
  const page: Page = session.page;
  try {
    await until("the app API", () => page.evaluate(() => typeof window.codebot?.saveSetup === "function"), Boolean);
    await page.evaluate(
      (model) => window.codebot.saveSetup({ preferredProvider: "codex", preferredModel: model }),
      FAKE_CODEX_MODEL,
    );
    const projectName = `Rust smoke ${Date.now().toString(36).slice(-4)}`;
    const detail = await page.evaluate((input) => window.codebot.projects.create(input), {
      name: projectName,
      mainFolder: folder,
      accessLevel: "open" as const,
      agents: [{ name: "Dev", role: "Developer" }],
    });
    const agentId = detail.agents[0]?.id;
    assert.ok(agentId, "the new project has its agent");
    await page.reload();
    await closeBlockingDialogs(page);
    await dismissToasts(page);
    const conversationOf = (id: string) => page.evaluate((agent) => window.codebot.agent.readConversation(agent), id);
    const waitForAnswer = (id: string, prompt: string) =>
      until(
        `the finished answer to "${prompt}"`,
        () => conversationOf(id),
        (snapshot) => {
          if (snapshot.activeTurnId !== null) return false;
          const asked = snapshot.messages.findLastIndex(
            (message) => message.author === "user" && message.text === prompt,
          );
          return (
            asked >= 0 &&
            snapshot.messages
              .slice(asked + 1)
              .some(
                (message) => fromAgent(message) && message.status === "completed" && /\w+ \w+ \w+/u.test(message.text),
              )
          );
        },
        120_000,
      );
    const sendAndWait = async (id: string, prompt: string) => {
      await page.evaluate((input) => window.codebot.agent.sendMessage(input), {
        agentId: id,
        text: prompt,
        clientMessageId: randomUUID(),
      });
      return waitForAnswer(id, prompt);
    };
    const checkTurns = (snapshot: Awaited<ReturnType<typeof conversationOf>>, prompts: string[], step: string) => {
      const users = snapshot.messages.filter((message) => message.author === "user");
      const outline = snapshot.messages.map((message) => ({
        id: message.id,
        author: message.author,
        turnId: message.turnId ?? null,
        createdAt: message.createdAt,
        status: message.status,
        delivery: message.delivery?.status ?? null,
        text: message.text.slice(0, 40),
      }));
      assert.deepEqual(
        users.map((message) => message.text),
        prompts,
        `the conversation keeps every user message (${step}): ${JSON.stringify({ revision: snapshot.revision, messages: outline }, null, 1)}`,
      );
      for (const message of users) {
        assert.ok(message.turnId, `the user message "${message.text}" has its turn`);
        assert.equal(
          message.delivery?.status ?? "completed",
          "completed",
          `the delivery of "${message.text}" completed`,
        );
        assert.ok(
          snapshot.messages.some((other) => fromAgent(other) && other.turnId === message.turnId),
          `an answer has the turn of "${message.text}"`,
        );
      }
    };
    const firstPrompt = "Hello from the Rust runtime smoke run.";
    const created = await page.evaluate((input) => window.codebot.agent.createAgent(input), {
      name: "Smoke agent",
      description: "Made by the Rust runtime smoke run.",
      avatarSeed: "rust-smoke",
      avatarHue: null,
      initialMessage: firstPrompt,
      provider: "codex" as const,
      model: FAKE_CODEX_MODEL,
    });
    checkTurns(await waitForAnswer(created.id, firstPrompt), [firstPrompt], "after the first answer");
    const followUp = "Tell me one more thing.";
    checkTurns(await sendAndWait(created.id, followUp), [firstPrompt, followUp], "after the second answer");
    const prompts = ["Say hello from the Rust turn engine.", "Say it once more, please."];
    await sendAndWait(agentId, prompts[0] ?? "");
    const finished = await sendAndWait(agentId, prompts[1] ?? "");
    checkTurns(finished, prompts, "in the project chat");
    const reply = finished.messages.filter(fromAgent).at(-1);
    assert.ok(reply, "the agent answered");
    assert.equal(reply.status, "completed", "the answer completed");
    const shown = reply.text.match(/[A-Za-z']+(?: [A-Za-z']+){2}/u)?.[0];
    assert.ok(shown, `the answer has words: ${reply.text.slice(0, 200)}`);
    const chats = page.getByRole("navigation", { name: "Chat list" });
    const answerShown = async () => {
      for (const match of await page.getByText(shown).all()) if (await match.isVisible()) return true;
      return false;
    };
    if (!(await answerShown())) await chats.getByText("Dev", { exact: true }).first().click();
    await until("the answer in the window", answerShown, Boolean, 60_000);
    const answer = reply.text;
    const log = appLog();
    const owned = log.match(/A turn runs on the Rust turn engine\./gu)?.length ?? 0;
    const problems = log
      .split("\n")
      .filter(
        (line) =>
          /rust-turn-route|rust-tool-route|rust-host-ports|The app has no port|Rust turn loop failed/u.test(line) &&
          /WARN|ERROR/u.test(line),
      );
    process.stdout.write(
      `${JSON.stringify({ parts, owned, problems, answer: answer.slice(-300), log: logPath }, null, 2)}\n`,
    );
    assert.ok(log.includes("The Rust turn engine runs new turns."), "the Rust turn engine started");
    if (parts.split(",").includes("data")) {
      assert.ok(log.includes("The Rust runtime reads its data from"), "the Rust runtime opened the app database");
    }
    if (parts.split(",").includes("tools")) {
      assert.ok(log.includes("The Rust tool router answers CodeBot tools."), "the Rust tool router started");
    }
    assert.ok(owned >= 1, "the Rust turn engine ran the turn");
    assert.deepEqual(problems, [], "no warnings of the Rust turn route");
    passed = true;
  } catch (error) {
    await page.screenshot({ path: join(work, "window.png") }).catch(() => undefined);
    throw error;
  } finally {
    await session.close();
  }
} catch (error) {
  process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
  process.stderr.write(`App log: ${logPath}\n`);
  if (existsSync(join(work, "window.png"))) process.stderr.write(`Window: ${join(work, "window.png")}\n`);
} finally {
  stopApp(app);
  await new Promise((done) => setTimeout(done, 2_000));
  await rm(join(ROOT, outDir), { recursive: true, force: true, maxRetries: 3, retryDelay: 200 });
  await rm(configFolder, { recursive: true, force: true, maxRetries: 3, retryDelay: 200 });
  if (!keep && passed) await rm(work, { recursive: true, force: true, maxRetries: 3, retryDelay: 200 });
}
process.stdout.write(
  `${passed ? "PASS: a chat turn ran end to end on the Rust turn engine." : `FAIL (kept ${work})`}\n`,
);
process.exit(passed ? 0 : 1);
