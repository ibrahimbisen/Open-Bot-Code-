import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { isVelmStageManifest } from "../src/renderer/src/features/velm/velm-stage";
import { clearVelmStage, planVelmStage, stageVelmWeb } from "./stage-velm-web";

const roots: string[] = [];

function tempRoot(): string {
  const root = mkdtempSync(join(tmpdir(), "velm-stage-"));
  roots.push(root);
  return root;
}

function write(root: string, path: string, content: string | Uint8Array): void {
  const file = join(root, ...path.split("/"));
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, content);
}

const SERVED = [
  "boards.html",
  "embed.js",
  "fonts/inter.woff2",
  "index.html",
  "shell.js",
  "tokens.css",
  "vellum_web.js",
  "vellum_web_bg.wasm",
  "version.txt",
];

function velmBuild(root: string): string {
  const dist = join(root, "velm", "web", "dist");
  for (const path of SERVED) write(dist, path, `served ${path}`);
  write(dist, "version.txt", "0123456789abcdef0123456789abcdef01234567-dirty\n");
  write(dist, "board.bin", "a real board");
  write(dist, "blobs/ab/cdef", "a real picture");
  write(dist, "probe.html", "diagnostics");
  write(dist, ".bundle-files", "boards.html\n");
  write(dist, "copy.vellum", "a board database");
  return dist;
}

function listed(folder: string): string[] {
  return readdirSync(folder, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile())
    .map((entry) =>
      join(entry.parentPath, entry.name)
        .slice(folder.length + 1)
        .split("\\")
        .join("/"),
    )
    .sort();
}

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

describe("stage-velm-web", () => {
  it("copies the served files and leaves board content and diagnostics behind", () => {
    const root = tempRoot();
    const target = join(root, "renderer", "public", "velm");

    const manifest = stageVelmWeb(velmBuild(root), target);

    expect(manifest.files.map((file) => file.path)).toEqual(SERVED);
    expect(manifest.velmCommit).toBe("0123456789abcdef0123456789abcdef01234567-dirty");
    expect(isVelmStageManifest(JSON.parse(readFileSync(join(target, "codebot-velm.json"), "utf8")))).toBe(true);
    expect(listed(target)).toEqual([...SERVED, ".gitignore", "biome.json", "codebot-velm.json"].sort());
    const wasm = manifest.files.find((file) => file.path === "vellum_web_bg.wasm");
    expect(wasm?.sha256).toBe(createHash("sha256").update("served vellum_web_bg.wasm").digest("hex"));
    expect(readFileSync(join(target, ".gitignore"), "utf8")).toBe("*\n");
    expect(JSON.parse(readFileSync(join(target, "biome.json"), "utf8"))).toEqual({
      root: false,
      extends: "//",
      files: { includes: ["!**"] },
    });
  });

  it("replaces an earlier stage but never a folder it did not make", () => {
    const root = tempRoot();
    const source = velmBuild(root);
    const target = join(root, "public", "velm");
    stageVelmWeb(source, target);
    write(target, "stale.js", "from an older build");

    stageVelmWeb(source, target);
    expect(existsSync(join(target, "stale.js"))).toBe(false);

    const foreign = join(root, "public", "other");
    write(foreign, "keep.txt", "not ours");
    expect(() => stageVelmWeb(source, foreign)).toThrow(/not a staged Velm web build/u);
    expect(readFileSync(join(foreign, "keep.txt"), "utf8")).toBe("not ours");
  });

  it("refuses a build without the files the page needs", () => {
    const root = tempRoot();
    const source = velmBuild(root);
    rmSync(join(source, "embed.js"));

    expect(() => stageVelmWeb(source, join(root, "public", "velm"))).toThrow(/embed\.js/u);
    expect(existsSync(join(root, "public", "velm"))).toBe(false);
    expect(planVelmStage(join(root, "missing")).missing).toEqual([
      "boards.html",
      "index.html",
      "embed.js",
      "vellum_web.js",
      "vellum_web_bg.wasm",
    ]);
  });

  it("refuses folders that overlap", () => {
    const root = tempRoot();
    const source = velmBuild(root);

    expect(() => stageVelmWeb(source, join(source, "velm"))).toThrow(/overlap/u);
    expect(() => stageVelmWeb(source, dirname(source))).toThrow(/overlap/u);
  });

  it("removes only its own stage", () => {
    const root = tempRoot();
    const target = join(root, "public", "velm");
    stageVelmWeb(velmBuild(root), target);

    expect(clearVelmStage(target)).toBe(true);
    expect(existsSync(target)).toBe(false);
    expect(clearVelmStage(target)).toBe(false);
    write(target, "keep.txt", "not ours");
    expect(() => clearVelmStage(target)).toThrow(/left alone/u);
    expect(existsSync(join(target, "keep.txt"))).toBe(true);
  });
});
