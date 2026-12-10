// @vitest-environment node

import { describe, expect, it, vi } from "vitest";
import {
  FILE_GRANT_LIMIT,
  FILE_NOT_GRANTED,
  forgetFileGrants,
  isFileId,
  mintFileGrant,
  rememberChosenPath,
  resolveFileGrant,
  resolveFileGrantOrChosen,
  resolveFileGrants,
} from "./file-grants";

function owner(id: number) {
  const listeners: Array<() => void> = [];
  return {
    id,
    once: (_event: "destroyed", listener: () => void) => void listeners.push(listener),
    destroy: () => {
      for (const listener of listeners) listener();
    },
  };
}

describe("file grants", () => {
  it("refuses a raw path", () => {
    expect(() => resolveFileGrant(101, "/Users/me/secret.txt")).toThrow(FILE_NOT_GRANTED);
    expect(() => resolveFileGrants(101, ["/etc/passwd"])).toThrow(FILE_NOT_GRANTED);
    expect(() => resolveFileGrant(101, `obc-file:${"0".repeat(32)}`)).toThrow(FILE_NOT_GRANTED);
  });

  it("resolves a minted id, again and again", () => {
    const window = owner(102);
    const id = mintFileGrant(window, "/Users/me/report.pdf");
    expect(isFileId(id)).toBe(true);
    expect(resolveFileGrant(102, id)).toBe("/Users/me/report.pdf");
    expect(resolveFileGrant(102, id)).toBe("/Users/me/report.pdf");
    expect(mintFileGrant(window, "/Users/me/report.pdf")).toBe(id);
  });

  it("works only in the window that got it", () => {
    const id = mintFileGrant(owner(103), "/Users/me/a.txt");
    expect(() => resolveFileGrant(104, id)).toThrow(FILE_NOT_GRANTED);
  });

  it("ends when the window is destroyed", () => {
    const window = owner(105);
    const id = mintFileGrant(window, "/Users/me/a.txt");
    window.destroy();
    expect(() => resolveFileGrant(105, id)).toThrow(FILE_NOT_GRANTED);
  });

  it("keeps at most 256 per window and drops the oldest", () => {
    const window = owner(106);
    const first = mintFileGrant(window, "/f/0");
    const ids = Array.from({ length: FILE_GRANT_LIMIT }, (_, index) => mintFileGrant(window, `/f/${index + 1}`));
    expect(() => resolveFileGrant(106, first)).toThrow(FILE_NOT_GRANTED);
    expect(resolveFileGrant(106, ids[0] ?? "")).toBe("/f/1");
    expect(resolveFileGrant(106, ids.at(-1) ?? "")).toBe(`/f/${FILE_GRANT_LIMIT}`);
    forgetFileGrants(106);
  });

  it("has no timer: an id still works long after it was minted", () => {
    vi.useFakeTimers();
    try {
      const id = mintFileGrant(owner(107), "/Users/me/a.txt");
      vi.advanceTimersByTime(7 * 24 * 60 * 60 * 1000);
      expect(resolveFileGrant(107, id)).toBe("/Users/me/a.txt");
    } finally {
      vi.useRealTimers();
    }
  });

  it("accepts a dialog result only in the window that got it", () => {
    rememberChosenPath(owner(108), "/Users/me/project");
    expect(resolveFileGrantOrChosen(108, "/Users/me/project")).toBe("/Users/me/project");
    expect(() => resolveFileGrantOrChosen(108, "/Users/me/other")).toThrow(FILE_NOT_GRANTED);
    expect(() => resolveFileGrantOrChosen(109, "/Users/me/project")).toThrow(FILE_NOT_GRANTED);
  });
});
