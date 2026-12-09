// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test reads the File objects that filesForPaths returns as plain Files and passes minimal fakes where the DOM types are expected.
import { describe, expect, it } from "vitest";
import { droppedPaths, filesForPaths } from "./drop-paths";
import { webUtils } from "./electron-shim";

describe("dropped file paths in the Tauri shell", () => {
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
