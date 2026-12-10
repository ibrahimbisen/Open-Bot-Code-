import { randomBytes } from "node:crypto";
import { rename, rm, writeFile } from "node:fs/promises";
import { basename, dirname, extname, join } from "node:path";
import type { VelmFileSaved, VelmSaveFileInput } from "@codebot/contracts/ipc";
import type { AppTextKey, AppTranslate } from "@codebot/i18n";
import { app, type BrowserWindow, dialog, type SaveDialogOptions } from "electron";

export interface VelmSaveSeams {
  readonly downloads: () => string;
  readonly choose: (options: SaveDialogOptions) => Promise<string | null>;
  readonly translate: AppTranslate;
  readonly write?: (path: string, bytes: Uint8Array) => Promise<void>;
}

const FILTERS: Readonly<Record<string, AppTextKey>> = {
  png: "dialog.filter.pngImage",
  pdf: "dialog.filter.pdfDocument",
  svg: "dialog.filter.svgImage",
  csv: "dialog.filter.csv",
  velm: "dialog.filter.velmBackup",
};

function saveOptions(name: string, seams: VelmSaveSeams): SaveDialogOptions {
  const extension = extname(name).slice(1).toLowerCase();
  const filter = FILTERS[extension];
  return {
    title: seams.translate("dialog.saveVelmExport"),
    defaultPath: join(seams.downloads(), name),
    ...(filter ? { filters: [{ name: seams.translate(filter), extensions: [extension] }] } : {}),
    showsTagField: false,
    properties: ["createDirectory", "showOverwriteConfirmation"],
  };
}

export async function writeWhole(path: string, bytes: Uint8Array): Promise<void> {
  const partial = join(dirname(path), `.${basename(path)}.${randomBytes(6).toString("hex")}.part`);
  try {
    await writeFile(partial, bytes, { flag: "wx" });
    await rename(partial, path);
  } catch (error) {
    await rm(partial, { force: true });
    throw error;
  }
}

export async function saveVelmFile(input: VelmSaveFileInput, seams: VelmSaveSeams): Promise<VelmFileSaved> {
  const path = await seams.choose(saveOptions(input.name, seams));
  if (!path) return { saved: false };
  await (seams.write ?? writeWhole)(path, input.bytes);
  return { saved: true };
}

export function electronVelmFileSaver(
  getParent: () => BrowserWindow | null,
  translate: AppTranslate,
): (input: VelmSaveFileInput) => Promise<VelmFileSaved> {
  const seams: VelmSaveSeams = {
    downloads: () => app.getPath("downloads"),
    translate,
    choose: async (options) => {
      const parent = getParent();
      const result =
        parent && !parent.isDestroyed()
          ? await dialog.showSaveDialog(parent, options)
          : await dialog.showSaveDialog(options);
      return result.canceled || !result.filePath ? null : result.filePath;
    },
  };
  return (input) => saveVelmFile(input, seams);
}
