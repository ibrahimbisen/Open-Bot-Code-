import type { CodeBotDesktopApi, HiddenReloadBlocker } from "@codebot/contracts/ipc";
import { untrack } from "solid-js";

interface HiddenReloadHold {
  blocker: HiddenReloadBlocker;
  held: () => boolean;
}

const holds = new Set<HiddenReloadHold>();
let shownWorkspaces = 0;
const TEXT_INPUT_TYPES = new Set(["", "text", "search", "email", "url", "tel", "number", "password"]);
const SAVED_COMPOSER = ".composer-wrap";
const OPEN_LAYER = '[role="dialog"], [role="alertdialog"], [role="menu"]';

export interface HiddenReloadPort {
  hiddenReload: CodeBotDesktopApi["hiddenReload"];
}

export function hiddenReloadPort(): HiddenReloadPort {
  return window.codebot;
}

export function holdHiddenReload(blocker: HiddenReloadBlocker, held: () => boolean): () => void {
  const hold = { blocker, held };
  holds.add(hold);
  return () => {
    holds.delete(hold);
  };
}

export function showWorkspaceForHiddenReload(): () => void {
  shownWorkspaces += 1;
  return () => {
    shownWorkspaces -= 1;
  };
}

function shown(element: Element): boolean {
  return element.getClientRects().length > 0;
}

function openLayerShown(): boolean {
  return [...document.querySelectorAll(OPEN_LAYER)].some(shown);
}

function unsavedTextShown(): boolean {
  for (const field of document.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea")) {
    if (field instanceof HTMLInputElement && !TEXT_INPUT_TYPES.has(field.type)) continue;
    if (field.disabled || field.readOnly || field.closest(SAVED_COMPOSER) || !shown(field)) continue;
    if (field.value.trim()) return true;
  }
  for (const editor of document.querySelectorAll<HTMLElement>("[contenteditable]")) {
    if (!editor.isContentEditable || editor.closest(SAVED_COMPOSER) || !shown(editor)) continue;
    if (editor.textContent?.trim()) return true;
  }
  return false;
}

export function hiddenReloadBlockers(): HiddenReloadBlocker[] {
  const found = new Set<HiddenReloadBlocker>();
  if (shownWorkspaces === 0) found.add("workspace");
  for (const hold of holds) if (untrack(hold.held)) found.add(hold.blocker);
  if (openLayerShown()) found.add("dialog");
  if (unsavedTextShown()) found.add("input");
  return [...found];
}
