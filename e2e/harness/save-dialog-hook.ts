// The save dialog of the Electron run takes the Tauri shell's test path (owner QA-E2E-B, agreed with QA-E2E):
// with `CODEBOT_SHELL_TEST_SAVE_DIR` set, `dialog.showSaveDialog` answers `<that folder>/<file name of defaultPath>`
// without a window, else it is canceled; the same rule as `test_input::save_answer_in` and
// `dialogs::split_default_path` of `crates/tauri-shell`. Evaluated in the Electron main process before the app starts.
// Without the variable it changes nothing (the native dialog stays).
import { mkdirSync } from "node:fs";
import { join } from "node:path";

/** The test paths both apps get, inside the session root: the sign-in page file (always: a sign-in never opens a real
 * browser) and, for QA-E2E-B runs (`CODEBOT_E2E_QA_B=1`), the test save folder (it is also the Tauri shell's Downloads
 * folder, so QA-E2E's loop does not get it). */
export function sharedTestPaths(root: string): Record<string, string> {
  const paths: Record<string, string> = { CODEBOT_E2E_SIGN_IN_PAGE_FILE: join(root, "sign-in-page.txt") };
  if (process.env.CODEBOT_E2E_QA_B === "1") {
    const saves = join(root, "saves");
    mkdirSync(saves, { recursive: true });
    paths.CODEBOT_SHELL_TEST_SAVE_DIR = saves;
  }
  return paths;
}

export const SAVE_DIALOG_HOOK = `(() => {
  const dir = process.env.CODEBOT_SHELL_TEST_SAVE_DIR;
  if (!dir) return false;
  const { dialog, BrowserWindow } = require("electron");
  const fs = require("node:fs");
  const path = require("node:path");
  const isDir = (target) => { try { return fs.statSync(target).isDirectory(); } catch { return null; } };
  const answer = (options) => {
    const raw = options && typeof options.defaultPath === "string" ? options.defaultPath : null;
    let name = null;
    if (raw !== null) {
      const folder = isDir(raw);
      const looksLikeFile = folder === null ? path.extname(raw) !== "" : !folder;
      if (looksLikeFile) name = path.basename(raw);
    }
    if (!path.isAbsolute(dir) || isDir(dir) !== true || !name || name !== path.basename(name)) return { canceled: true };
    return { canceled: false, filePath: path.join(dir, name) };
  };
  const pick = (first, second) => (first instanceof BrowserWindow ? second : first);
  globalThis.__codebotE2eSaves = [];
  dialog.showSaveDialog = async (first, second) => {
    const result = answer(pick(first, second));
    globalThis.__codebotE2eSaves.push(result);
    return result;
  };
  dialog.showSaveDialogSync = (first, second) => {
    const result = answer(pick(first, second));
    globalThis.__codebotE2eSaves.push(result);
    return result.canceled ? undefined : result.filePath;
  };
  return true;
})()`;
