// @vitest-environment node

import { chmod, mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { VelmSaveFileInput } from "@codebot/contracts/ipc";
import { translateFor } from "@codebot/i18n";
import type { SaveDialogOptions } from "electron";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { electronVelmFileSaver, saveVelmFile, type VelmSaveSeams } from "./velm-save-file";

const { electron } = vi.hoisted(() => ({
  electron: {
    downloads: "",
    showSaveDialog: vi.fn(),
  },
}));

vi.mock("electron", () => ({
  app: { getPath: (name: string) => (name === "downloads" ? electron.downloads : "") },
  dialog: { showSaveDialog: electron.showSaveDialog },
}));

const translate = translateFor("en");

interface Export extends VelmSaveFileInput {
  readonly filter: string;
}

const PNG: Export = {
  name: "Plan ✨.png",
  mime: "image/png",
  bytes: new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13]),
  filter: "PNG image",
};
const PDF: Export = {
  name: "Plan.pdf",
  mime: "application/pdf",
  bytes: new TextEncoder().encode("%PDF-1.7\n%âãÏÓ\n"),
  filter: "PDF document",
};
const SVG: Export = {
  name: "Plan.svg",
  mime: "image/svg+xml",
  bytes: new TextEncoder().encode('<svg xmlns="http://www.w3.org/2000/svg"><text>Çalışma 计划</text></svg>'),
  filter: "SVG image",
};
const CSV: Export = {
  name: "Plan.csv",
  mime: "text/csv",
  bytes: new TextEncoder().encode('\uFEFFType,Text\nsticky,"a, b"\n'),
  filter: "CSV files",
};
const VELM: Export = {
  name: "Plan.VELM",
  mime: "application/octet-stream",
  bytes: Uint8Array.from({ length: 4096 }, (_, index) => index % 256),
  filter: "Velm board backup",
};
const EXPORTS = [PNG, PDF, SVG, CSV, VELM];

let folder = "";

beforeEach(async () => {
  folder = await mkdtemp(join(tmpdir(), "velm-save-"));
  electron.downloads = join(folder, "Downloads");
  electron.showSaveDialog.mockReset();
});

afterEach(async () => {
  await rm(folder, { recursive: true, force: true });
});

function seamsChoosing(path: string | null): VelmSaveSeams & { readonly asked: SaveDialogOptions[] } {
  const asked: SaveDialogOptions[] = [];
  return {
    asked,
    downloads: () => electron.downloads,
    translate,
    choose: async (options) => {
      asked.push(options);
      return path;
    },
  };
}

describe("saving a Velm export", () => {
  it("writes each of the five formats byte for byte where the person chose", async () => {
    for (const file of EXPORTS) {
      const target = join(folder, `chosen-${file.name}`);
      const seams = seamsChoosing(target);
      expect(await saveVelmFile(file, seams)).toEqual({ saved: true });
      expect(new Uint8Array(await readFile(target))).toEqual(file.bytes);
      const [options] = seams.asked;
      expect(options?.defaultPath).toBe(join(electron.downloads, file.name));
      expect(options?.title).toBe("Save the Velm export");
      expect(options?.filters).toEqual([
        { name: file.filter, extensions: [file.name.split(".").at(-1)?.toLowerCase()] },
      ]);
    }
    expect((await readdir(folder)).filter((name) => name.endsWith(".part"))).toEqual([]);
  });

  it("offers every file type for a name it does not know", async () => {
    const seams = seamsChoosing(join(folder, "notes"));
    await saveVelmFile({ name: "notes", mime: "text/plain", bytes: new Uint8Array([1]) }, seams);
    expect(seams.asked[0]?.filters).toBeUndefined();
  });

  it("fails with the system's reason when the folder may not be written, and leaves nothing there", async () => {
    const locked = join(folder, "locked");
    await mkdir(locked);
    await chmod(locked, 0o555);
    try {
      const failure = saveVelmFile(PNG, seamsChoosing(join(locked, "Plan.png")));
      await expect(failure).rejects.toMatchObject({ code: "EACCES" });
      await expect(failure).rejects.toThrow(/^EACCES: permission denied/u);
      expect(await readdir(locked)).toEqual([]);
    } finally {
      await chmod(locked, 0o755);
    }
  });

  it("writes nothing when the person cancels", async () => {
    const seams = seamsChoosing(null);
    expect(await saveVelmFile(PNG, seams)).toEqual({ saved: false });
    expect(await readdir(folder)).toEqual([]);
  });

  it("replaces a file the person chose to replace, and keeps it whole when the write fails", async () => {
    const target = join(folder, "Plan.svg");
    await writeFile(target, "old");
    expect(await saveVelmFile(SVG, seamsChoosing(target))).toEqual({ saved: true });
    expect(await readFile(target, "utf8")).toContain("Çalışma 计划");

    const missingFolder = join(folder, "gone", "Plan.svg");
    await expect(saveVelmFile(SVG, seamsChoosing(missingFolder))).rejects.toThrow("ENOENT");
    const failing = { ...seamsChoosing(target), write: async () => Promise.reject(new Error("disk full")) };
    await expect(saveVelmFile(PNG, failing)).rejects.toThrow("disk full");
    expect(await readFile(target, "utf8")).toContain("Çalışma 计划");

    const taken = join(folder, "taken");
    await mkdir(taken);
    await writeFile(join(taken, "keep.txt"), "kept");
    await expect(saveVelmFile(PNG, seamsChoosing(taken))).rejects.toThrow();
    expect(await readFile(join(taken, "keep.txt"), "utf8")).toBe("kept");
    expect((await readdir(folder)).sort()).toEqual(["Plan.svg", "taken"]);
  });

  it("uses Electron's save panel, starting in the Downloads folder", async () => {
    const target = join(folder, "Plan.pdf");
    const save = electronVelmFileSaver(() => null, translate);
    electron.showSaveDialog.mockResolvedValueOnce({ canceled: false, filePath: target });
    expect(await save(PDF)).toEqual({ saved: true });
    expect(electron.showSaveDialog).toHaveBeenCalledWith(
      expect.objectContaining({ title: "Save the Velm export", defaultPath: join(electron.downloads, "Plan.pdf") }),
    );
    expect(await readFile(target, "utf8")).toBe("%PDF-1.7\n%âãÏÓ\n");

    electron.showSaveDialog.mockResolvedValueOnce({ canceled: true, filePath: "" });
    expect(await save(PDF)).toEqual({ saved: false });
    electron.showSaveDialog.mockResolvedValueOnce({ canceled: false, filePath: "" });
    expect(await save(PDF)).toEqual({ saved: false });
  });
});
