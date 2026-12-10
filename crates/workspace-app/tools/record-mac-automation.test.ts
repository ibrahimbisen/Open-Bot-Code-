// biome-ignore-all lint: fixture recorder, run by hand.
// Records `mac-automation:request` of the Electron app: the real handler (`mac-automation-handlers.ts` on
// `requestMacAutomation`), called through `ipcMain` as Electron does, with a fake `osascript` first on `PATH` (never the
// real one: no system prompt). The fake logs its arguments and answers by the app's bundle id: success, the
// "not authorized" error (-1743) on stderr, another error, -1743 on stdout only, a kill by a signal.
//   PATH=<node 24>/bin:$PATH node_modules/.bin/vitest run --config crates/workspace-app/tools/vitest.config.ts
// crates/workspace-app/tests/mac_automation.rs replays the fixture against codebot_workspace_app with the same fake.
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { IPC_ENDPOINTS } from "@codebot/contracts/ipc";
import { afterAll, test, vi } from "vitest";
import { macAutomationIpcHandlers } from "../../../src/main/ipc/mac-automation-handlers";

const electron = vi.hoisted(() => ({ handlers: new Map<string, (event: unknown, payload: unknown) => unknown>() }));
vi.mock("electron", () => ({
  ipcMain: {
    handle: (channel: string, listener: (event: unknown, payload: unknown) => unknown) =>
      electron.handlers.set(channel, listener),
  },
}));

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "tests", "fixtures", "mac-automation.json");
const bin = mkdtempSync(join(tmpdir(), "wsapp-osascript-"));
afterAll(() => rmSync(bin, { recursive: true, force: true }));

/** The fake `osascript`, with `<log>` for the file that gets its arguments (the replay writes the same program). */
export const FAKE = `#!/bin/sh
{ printf 'call %s\\n' "$#"; for argument in "$@"; do printf '%s\\n<end>\\n' "$argument"; done; } >> '<log>'
case "$2" in
  *com.apple.mail*|*com.apple.iCal*) exit 0 ;;
  *com.apple.Notes*) echo "36:41: execution error: Not authorized to send Apple events to Notes. (-1743)" >&2; exit 1 ;;
  *com.apple.Safari*) echo "12:20: execution error: Safari got an error: Application isn't running. (-600)" >&2; exit 1 ;;
  *com.apple.reminders*) echo "(-1743)"; exit 1 ;;
  *com.apple.MobileSMS*) kill -TERM $$ ;;
  *) echo "unknown" >&2; exit 3 ;;
esac
`;

const log = join(bin, "calls.log");
writeFileSync(join(bin, "osascript"), FAKE.replace("<log>", log));
chmodSync(join(bin, "osascript"), 0o755);

function calls(): string[][] {
  let text = "";
  try {
    text = readFileSync(log, "utf8");
  } catch {
    return [];
  }
  rmSync(log, { force: true });
  const found: string[][] = [];
  const lines = text.split("\n");
  for (let index = 0; index < lines.length; index += 1) {
    const match = /^call (\d+)$/.exec(lines[index] ?? "");
    if (!match) continue;
    const args: string[] = [];
    for (let count = Number(match[1]); count > 0; count -= 1) {
      const parts: string[] = [];
      index += 1;
      while (lines[index] !== "<end>") parts.push(lines[index++] ?? "");
      args.push(parts.join("\n"));
    }
    found.push(args);
  }
  return found;
}

test("record mac-automation:request", async () => {
  delete process.env.ELECTRON_RENDERER_URL;
  process.env.PATH = `${bin}:${process.env.PATH}`;
  const event = { senderFrame: { url: "codebot-app://app/index.html" } };
  const cases: unknown[] = [];
  const all = ["calendar", "contacts", "mail", "notes", "reminders", "messages", "safari"];
  const inputs: unknown[] = [
    all,
    ["mail", "notes", "mail", "safari", "notes"],
    [],
    ["messages"],
    ["finder"],
    ["mail", 5],
    "mail",
    null,
    { 0: "mail" },
  ];
  for (const platform of ["darwin", "linux", "win32"] as const) {
    electron.handlers.clear();
    const { macAutomation } = macAutomationIpcHandlers({ platform });
    macAutomation.request(IPC_ENDPOINTS.macAutomation.request.channel);
    const listener = electron.handlers.get("mac-automation:request");
    if (!listener) throw new Error("no handler");
    for (const params of platform === "darwin" ? inputs : inputs.slice(0, 3)) {
      let result: unknown;
      try {
        result = { answer: await listener(event, params) };
      } catch (error) {
        result = { error: { name: (error as Error).name, message: (error as Error).message } };
      }
      cases.push({ platform, params, ...(result as object), calls: calls() });
    }
  }
  const fixture = {
    note: "Recorded by crates/workspace-app/tools/record-mac-automation.test.ts; `program` is the fake osascript, <log> its log file.",
    program: FAKE,
    cases,
  };
  writeFileSync(out, `${JSON.stringify(fixture, null, 1)}\n`);
});
