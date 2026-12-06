import assert from "node:assert/strict";
import { readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { join } from "node:path";
import { redactText } from "@codebot/logging";
import { app, BrowserWindow, webContents } from "electron";
import { BrowserHost } from "../src/backend/browser-host";
import { runCauseEffect } from "../src/backend/effect-boundary";
import { browserSwitchControl, createBrowserSwitchPreferenceStore } from "../src/main/browser-switch-store";

const argument = (name: string) => {
  const value = process.argv.find((item) => item.startsWith(`--${name}=`))?.slice(name.length + 3);
  if (!value) throw new Error(`Missing ${name}.`);
  return value;
};
const fixtureRoot = argument("fixture-root");
const reportPath = argument("report-path");
const OWNERS = [{ id: "fixture-agent", threadId: "fixture-thread" }];
const OFF_TEXT = /browser is off/i;
const cases: string[] = [];

const server = createServer((_request, response) => {
  response.setHeader("Content-Type", "text/html; charset=utf-8");
  response.setHeader("Set-Cookie", "fixture=kept; Max-Age=86400; Path=/");
  response.end("<!doctype html><title>Fixture</title><p>Fixture page</p>");
});

void main().catch(async (error) => {
  process.stderr.write(`${redactText(String(error instanceof Error ? error.stack : error))}\n`);
  await writeFile(reportPath, `${JSON.stringify({ status: "failed", cases }, null, 2)}\n`);
  app.exit(1);
});

function pageCount(origin: string): number {
  return webContents.getAllWebContents().filter((contents) => contents.getURL().startsWith(origin)).length;
}

async function main(): Promise<void> {
  app.setPath("userData", join(fixtureRoot, "profile"));
  app.setPath("sessionData", join(fixtureRoot, "session"));
  if (process.platform === "darwin") app.setActivationPolicy("accessory");
  app.on("window-all-closed", () => undefined);
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  assert(address && typeof address === "object", "Fixture server address missing.");
  const origin = `http://127.0.0.1:${address.port}`;
  await app.whenReady();
  const window = new BrowserWindow({
    show: false,
    webPreferences: { sandbox: true, contextIsolation: true, nodeIntegration: false },
  });
  const statePath = join(fixtureRoot, "tabs.json");
  const preferencePath = join(fixtureRoot, "browser-switch.json");
  const store = createBrowserSwitchPreferenceStore(preferencePath);
  await runCauseEffect(store.load());
  const options = { enabled: () => store.get().enabled };
  const host = new BrowserHost(window, join(fixtureRoot, "downloads"), statePath, options);
  const control = browserSwitchControl(store, host);
  const open = (target: BrowserHost) =>
    runCauseEffect(target.open(`${origin}/page`, "fixture-thread", "fixture-agent"));
  const openTool = (target: BrowserHost) =>
    runCauseEffect(
      target.handleDynamicTool({
        namespace: "codebot_browser",
        tool: "open",
        arguments: { url: `${origin}/tool` },
        ownerAgentId: "fixture-agent",
        threadId: "fixture-thread",
        turnId: "fixture-turn",
        callId: "browser-switch",
      }),
    );

  assert.equal(control.get().enabled, true);
  await open(host);
  await runCauseEffect(host.open(`${origin}/mine`, null, null));
  assert.equal(host.listTabs().length, 2);
  assert.equal(pageCount(origin), 2);
  const savedTabs = await readFile(statePath, "utf8");
  assert.ok(savedTabs.includes(`${origin}/page`));
  cases.push("the browser is on by default and opens tabs");

  await runCauseEffect(control.set(false));
  assert.equal(host.listTabs().length, 0);
  assert.equal(pageCount(origin), 0);
  assert.ok(!(await readFile(statePath, "utf8")).includes(origin));
  cases.push("turning the browser off closes agent and user tabs and their pages");

  await assert.rejects(open(host), OFF_TEXT);
  const refused = await openTool(host);
  assert.equal(refused.success, false);
  assert.match(JSON.stringify(refused.contentItems), OFF_TEXT);
  assert.equal(host.listTabs().length, 0);
  assert.equal(pageCount(origin), 0);
  cases.push("a person and an agent cannot open a tab while it is off");

  const reloaded = createBrowserSwitchPreferenceStore(preferencePath);
  await runCauseEffect(reloaded.load());
  assert.equal(reloaded.get().enabled, false);
  await writeFile(statePath, savedTabs);
  const restarted = new BrowserHost(window, join(fixtureRoot, "downloads"), statePath, {
    enabled: () => reloaded.get().enabled,
  });
  await runCauseEffect(restarted.restore(OWNERS));
  assert.equal(restarted.listTabs().length, 0);
  assert.equal(pageCount(origin), 0);
  await runCauseEffect(restarted.destroy());
  cases.push("the choice survives a restart and no saved tab returns");

  await runCauseEffect(control.set(true));
  const tab = await open(host);
  assert.equal(host.listTabs().length, 1);
  const contents = webContents.getAllWebContents().find((item) => item.getURL() === `${origin}/page`);
  assert.ok(contents, "The reopened page is missing.");
  const cookies = await contents.session.cookies.get({ url: origin, name: "fixture" });
  assert.equal(cookies[0]?.value, "kept");
  await runCauseEffect(host.close(tab.id));
  cases.push("turning it on again opens tabs and keeps cookies");

  await runCauseEffect(host.destroy());
  window.destroy();
  server.close();
  await writeFile(reportPath, `${JSON.stringify({ status: "passed", cases }, null, 2)}\n`);
  app.exit(0);
}
