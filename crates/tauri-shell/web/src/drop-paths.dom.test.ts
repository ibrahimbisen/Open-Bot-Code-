// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test reads the File objects that filesForPaths returns as plain Files and passes minimal fakes where the DOM types are expected.
import { afterEach, describe, expect, it, vi } from "vitest";
import { dropPayload, droppedPaths, filesForPaths, installDropPaths } from "./drop-paths";
import { webUtils } from "./electron-shim";

function installTauri(label: string | null) {
  const listen = vi.fn((_name: string, _cb: unknown, _options?: unknown) => Promise.resolve(() => {}));
  Object.assign(window, { __TAURI__: { event: { listen } } });
  if (label !== null) Object.assign(window, { __TAURI_INTERNALS__: { metadata: { currentWebview: { label } } } });
  return listen;
}

describe("dropped file paths in the Tauri shell", () => {
  afterEach(() => {
    Reflect.deleteProperty(window, "__TAURI__");
    Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
  });

  it("takes only the drops of its own window: Tauri also gives a listener without a target the drops of others", () => {
    const listen = installTauri("chat-2");
    installDropPaths();
    expect(listen).toHaveBeenCalledTimes(1);
    expect(listen).toHaveBeenCalledWith("tauri://drag-drop", expect.any(Function), { target: "chat-2" });
  });

  it("reads Tauri's drop payload and ignores anything else", () => {
    expect(dropPayload({ paths: ["/a.md", "/b.png"], position: { x: 20, y: 40.5 } })).toEqual({
      paths: ["/a.md", "/b.png"],
      x: 20,
      y: 40.5,
    });
    expect(dropPayload({ paths: ["/a.md", 7, ""], position: { x: Number.NaN } })).toEqual({
      paths: ["/a.md"],
      x: 0,
      y: 0,
    });
    for (const value of [
      null,
      "x",
      { paths: [] },
      { paths: [1, ""] },
      { paths: "/a.md" },
      { position: { x: 1, y: 1 } },
    ]) {
      expect(dropPayload(value)).toBeNull();
    }
  });

  it("does not listen for drops without the webview label or outside Tauri", () => {
    const listen = installTauri(null);
    installDropPaths();
    expect(listen).not.toHaveBeenCalled();
    Reflect.deleteProperty(window, "__TAURI__");
    Object.assign(window, { __TAURI_INTERNALS__: { metadata: { currentWebview: { label: "main" } } } });
    expect(() => installDropPaths()).not.toThrow();
  });

  it("makes one named file per path and remembers the full path", () => {
    const files = filesForPaths(["/Users/a/work/notes.md", "C:\\Users\\a\\pic.png", "/only-a-folder/"]);
    expect(files.map((file) => file.name)).toEqual(["notes.md", "pic.png", "only-a-folder"]);
    expect(droppedPaths.get(files[0] as File)).toBe("/Users/a/work/notes.md");
    expect(droppedPaths.get(files[1] as File)).toBe("C:\\Users\\a\\pic.png");
  });

  it("gives the path through the same call that Electron's preload uses", () => {
    const [file] = filesForPaths(["/tmp/x.txt"]);
    expect(webUtils.getPathForFile(file as File)).toBe("/tmp/x.txt");
    expect(webUtils.getPathForFile(new File(["x"], "x.txt"))).toBe("");
  });
});
