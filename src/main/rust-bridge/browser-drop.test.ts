import { describe, expect, it } from "vitest";
import { decodeLiveViewDrop } from "./browser-drop";

describe("dropped files of the live view", () => {
  it("accepts paths with a point inside the frame", () => {
    expect(decodeLiveViewDrop({ paths: ["/tmp/a.txt"], x: 0.5, y: 1, sequence: 3 })).toEqual({
      paths: ["/tmp/a.txt"],
      x: 0.5,
      y: 1,
      sequence: 3,
    });
  });

  it("refuses no files, too many files, odd paths and points outside the frame", () => {
    expect(() => decodeLiveViewDrop({ paths: [], x: 0, y: 0 })).toThrow();
    expect(() => decodeLiveViewDrop({ paths: Array.from({ length: 11 }, () => "/a"), x: 0, y: 0 })).toThrow();
    expect(() => decodeLiveViewDrop({ paths: [""], x: 0, y: 0 })).toThrow();
    expect(() => decodeLiveViewDrop({ paths: [3], x: 0, y: 0 })).toThrow();
    expect(() => decodeLiveViewDrop({ paths: ["/a"], x: 2, y: 0 })).toThrow();
    expect(() => decodeLiveViewDrop({ paths: ["/a"], x: 0, y: 0, sequence: -1 })).toThrow();
    expect(() => decodeLiveViewDrop("x")).toThrow();
  });
});
