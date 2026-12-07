import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import { LOCAL_SERVER_ID } from "@codebot/contracts/ipc";
import { en } from "@codebot/i18n";
import type { Locator, Page } from "playwright-core";
import { connectChannelE2e, writeReport } from "./channel-e2e-support";

const NAME = "my-computers";
const OUT = resolve(import.meta.dirname, `../.codebot-build/${NAME}`);
const WAIT_MS = 60_000;
const OS_TEXT: Record<string, string> = {
  darwin: en["remoteDesktop.computers.os.darwin"],
  win32: en["remoteDesktop.computers.os.win32"],
  linux: en["remoteDesktop.computers.os.linux"],
};

interface RowReport {
  name: string;
  text: string;
  buttonDisabled: boolean;
  reason: string | null;
}

function computersList(page: Page): Locator {
  return page.getByRole("list", { name: en["remoteDesktop.computers.title"], exact: true });
}

function rail(page: Page): Locator {
  return page.getByRole("navigation", { name: en["app.rail.label"], exact: true });
}

async function openPage(page: Page): Promise<void> {
  await rail(page).getByRole("button", { name: en["app.rail.computers"], exact: true }).click();
  await computersList(page).waitFor({ timeout: WAIT_MS });
}

interface MyComputersReport {
  originalRemoteDesktop: boolean;
  servers?: { id: string; kind: string; state: string }[];
  thisComputer?: RowReport;
  turnOnSaved?: boolean;
  otherComputers?: RowReport[];
  closed?: boolean;
}

async function readRow(row: Locator): Promise<RowReport> {
  const button = row.getByRole("button", { name: en["remoteDesktop.computers.open"] });
  const reasonId = await button.getAttribute("aria-describedby");
  return {
    name: (await row.locator(".computers-page-row-name").textContent()) ?? "",
    text: (await row.textContent()) ?? "",
    buttonDisabled: await button.isDisabled(),
    reason: reasonId ? await row.locator(`[id="${reasonId}"]`).textContent() : null,
  };
}

async function setRemoteDesktop(page: Page, enabled: boolean): Promise<void> {
  await page.evaluate(
    ({ serverId, on }) =>
      window.codebot.hostAdmin.setAdvancedFeature({ feature: "remoteDesktop", enabled: on }, serverId),
    { serverId: LOCAL_SERVER_ID, on: enabled },
  );
}

mkdirSync(OUT, { recursive: true });
const session = await connectChannelE2e(`${NAME}-e2e`);
const page = session.page;
const originalFeatures = await page.evaluate(
  (serverId) => window.codebot.hostAdmin.getAdvancedFeatures(serverId),
  LOCAL_SERVER_ID,
);
const report: MyComputersReport = { originalRemoteDesktop: originalFeatures.remoteDesktop === true };
try {
  const servers = await page.evaluate(() => window.codebot.servers.list());
  const appPlatform = await page.evaluate(() => window.codebot.getAppInfo().then((info) => info.platform));
  report.servers = servers.map((server) => ({ id: server.id, kind: server.kind, state: server.state }));

  await setRemoteDesktop(page, false);
  await page.reload();
  await rail(page).waitFor({ timeout: WAIT_MS });
  await openPage(page);
  const rows = computersList(page).getByRole("listitem");
  await page.waitForFunction(
    (count) => document.querySelectorAll(".computers-page-list > li").length === count,
    servers.length,
  );
  assert.equal(await rows.count(), servers.length, "The page does not list every known computer.");

  const local = rows.filter({ hasText: en["remoteDesktop.computers.thisComputer"] }).first();
  await local.getByRole("progressbar", { name: en["files.machine.cpu"] }).waitFor({ timeout: WAIT_MS });
  await local.getByRole("progressbar", { name: en["files.machine.memory"] }).waitFor({ timeout: WAIT_MS });
  const localRow = await readRow(local);
  report.thisComputer = localRow;
  assert.ok(localRow.text.includes(en["remoteDesktop.computers.state.online"]), "This computer is not online.");
  const osText = OS_TEXT[appPlatform];
  assert.ok(osText && localRow.text.includes(osText), `This computer does not show ${appPlatform}.`);
  assert.equal(localRow.buttonDisabled, true, "Remote desktop to this computer is not disabled.");
  assert.equal(localRow.reason, en["remoteDesktop.computers.block.thisComputer"]);

  const notice = page.getByRole("note").filter({ hasText: en["remoteDesktop.computers.off.title"] });
  await notice.waitFor({ timeout: WAIT_MS });
  await page.screenshot({ path: resolve(OUT, "feature-off.png") });
  await notice.getByRole("button", { name: en["remoteDesktop.computers.off.turnOn"], exact: true }).click();
  await notice.waitFor({ state: "hidden", timeout: WAIT_MS });
  const turnedOn = await page.evaluate(
    (serverId) => window.codebot.hostAdmin.getAdvancedFeatures(serverId),
    LOCAL_SERVER_ID,
  );
  assert.equal(turnedOn.remoteDesktop, true, "Turn on did not save the remote desktop switch.");
  report.turnOnSaved = true;

  const others: RowReport[] = [];
  for (let index = 0; index < (await rows.count()); index += 1) {
    const row = rows.nth(index);
    const read = await readRow(row);
    if (read.text.includes(en["remoteDesktop.computers.thisComputer"])) continue;
    assert.ok(read.buttonDisabled || read.reason === null, `${read.name} has a reason but an enabled button.`);
    others.push(read);
  }
  report.otherComputers = others;
  await page.screenshot({ path: resolve(OUT, "my-computers.png") });

  await rail(page).getByRole("button", { name: en["app.rail.agents"], exact: true }).click();
  await computersList(page).waitFor({ state: "hidden", timeout: WAIT_MS });
  report.closed = true;
} finally {
  await page.screenshot({ path: resolve(OUT, "last.png") });
  await setRemoteDesktop(page, originalFeatures.remoteDesktop === true).catch(() => undefined);
  writeReport(NAME, report);
  await session.close();
}
