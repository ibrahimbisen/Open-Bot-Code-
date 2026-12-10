import { isVelmSaveFileName } from "@codebot/contracts/ipc";
import { describe, expect, it } from "vitest";
import {
  readVelmFrameMessage,
  VELM_SAVE_BYTES_LIMIT,
  type VelmTheme,
  velmEmbedOrigin,
  velmFileSavedMessage,
  velmFlushMessage,
  velmFrameUrl,
  velmInitMessage,
  velmOpenBoardMessage,
  velmSaveMime,
  velmSaveName,
  velmThemeMessage,
  velmVisibilityMessage,
} from "./velm-embed-protocol";

const theme: VelmTheme = { mode: "dark", colors: { canvas: "#1a1a1a", accent: "#007cf7" }, font: "Inter, sans-serif" };

describe("readVelmFrameMessage", () => {
  it("reads every message Velm sends", () => {
    expect(readVelmFrameMessage({ type: "velm:hello", protocol: 1, page: "library", board: null })).toEqual({
      type: "hello",
      supported: true,
    });
    expect(readVelmFrameMessage({ type: "velm:ready", protocol: 1, page: "library" })).toEqual({ type: "ready" });
    expect(
      readVelmFrameMessage({
        type: "velm:state",
        protocol: 1,
        page: "board",
        board: { id: "b1", title: "Plan" },
        tabs: [{ id: "b1", title: "Plan", unsaved: true }],
        unsaved: true,
      }),
    ).toEqual({ type: "state", board: { id: "b1", title: "Plan" }, tabs: 1, unsaved: true });
    expect(readVelmFrameMessage({ type: "velm:flushed", protocol: 1, id: "f1", unsaved: false })).toEqual({
      type: "flushed",
      id: "f1",
      unsaved: false,
    });
    expect(readVelmFrameMessage({ type: "velm:open-link", protocol: 1, url: "https://example.com/a" })).toEqual({
      type: "open-link",
      url: "https://example.com/a",
    });
  });

  it("keeps the fatal flag and gives the documented default when it is missing", () => {
    expect(readVelmFrameMessage({ type: "velm:error", protocol: 1, code: "unauthorized", message: "401" })).toEqual({
      type: "error",
      code: "unauthorized",
      message: "401",
      fatal: true,
    });
    expect(readVelmFrameMessage({ type: "velm:error", protocol: 1, code: "board-missing" })).toEqual({
      type: "error",
      code: "board-missing",
      message: null,
      fatal: false,
    });
    expect(readVelmFrameMessage({ type: "velm:error", protocol: 1, code: "internal", fatal: true })).toMatchObject({
      fatal: true,
    });
    expect(readVelmFrameMessage({ type: "velm:error", protocol: 1, code: "made-up", fatal: false })).toMatchObject({
      code: "internal",
      fatal: false,
    });
  });

  it("treats a flush answer without a clear unsaved flag as unsaved", () => {
    expect(readVelmFrameMessage({ type: "velm:flushed", protocol: 1, id: "f1" })).toMatchObject({ unsaved: true });
    expect(readVelmFrameMessage({ type: "velm:flushed", protocol: 1, id: "f1", unsaved: "no" })).toMatchObject({
      unsaved: true,
    });
  });

  it("ignores messages from another protocol version, except a hello that shows the mismatch", () => {
    expect(readVelmFrameMessage({ type: "velm:hello", protocol: 2 })).toEqual({ type: "hello", supported: false });
    expect(readVelmFrameMessage({ type: "velm:hello" })).toBeNull();
    expect(readVelmFrameMessage({ type: "velm:ready", protocol: 2 })).toBeNull();
    expect(readVelmFrameMessage({ type: "velm:ready" })).toBeNull();
  });

  it("drops what it cannot trust", () => {
    expect(readVelmFrameMessage(null)).toBeNull();
    expect(readVelmFrameMessage("velm:ready")).toBeNull();
    expect(readVelmFrameMessage({ type: "velm:unknown", protocol: 1 })).toBeNull();
    expect(readVelmFrameMessage({ type: "velm:open-link", protocol: 1, url: "javascript:alert(1)" })).toBeNull();
    expect(readVelmFrameMessage({ type: "velm:open-link", protocol: 1, url: "file:///etc/passwd" })).toBeNull();
    expect(readVelmFrameMessage({ type: "velm:state", protocol: 1, board: { title: "No id" } })).toBeNull();
    expect(readVelmFrameMessage({ type: "velm:flushed", protocol: 1, id: 7, unsaved: false })).toBeNull();
  });
});

describe("the host side", () => {
  it("never puts the token or the API address into the frame URL", () => {
    const url = new URL(velmFrameUrl("codebot-app://app/index.html", "board 1"));
    expect(url.href).toBe("codebot-app://app/velm/boards.html?embed=1&board=board+1");
    expect(velmFrameUrl("http://localhost:5199/", null)).toBe("http://localhost:5199/velm/boards.html?embed=1");
  });

  it("builds the messages of protocol 1", () => {
    expect(velmInitMessage({ apiBase: "http://127.0.0.1:41234", token: "t".repeat(64) }, theme)).toEqual({
      type: "velm:init",
      protocol: 1,
      token: "t".repeat(64),
      apiBase: "http://127.0.0.1:41234",
      theme: "dark",
      colors: { canvas: "#1a1a1a", accent: "#007cf7" },
      font: "Inter, sans-serif",
    });
    expect(velmThemeMessage({ ...theme, mode: "light", font: null })).toEqual({
      type: "velm:set-theme",
      protocol: 1,
      theme: "light",
      colors: { canvas: "#1a1a1a", accent: "#007cf7" },
    });
    expect(velmOpenBoardMessage("b1")).toEqual({ type: "velm:open-board", protocol: 1, id: "b1" });
  });

  it("sends the app's clock with the theme, and leaves it out when it is not known", () => {
    const connection = { apiBase: "http://127.0.0.1:41234", token: "t".repeat(64) };
    expect(velmInitMessage(connection, { ...theme, clock: "24" })).toMatchObject({ type: "velm:init", clock: "24" });
    expect(velmThemeMessage({ ...theme, clock: "12" })).toMatchObject({ type: "velm:set-theme", clock: "12" });
    expect(velmInitMessage(connection, { ...theme, clock: null })).not.toHaveProperty("clock");
    expect(velmThemeMessage(theme)).not.toHaveProperty("clock");
  });

  it("builds the other host messages", () => {
    expect(velmVisibilityMessage(false)).toEqual({ type: "velm:visibility", protocol: 1, visible: false });
    expect(velmFlushMessage("f1")).toEqual({ type: "velm:flush", protocol: 1, id: "f1" });
  });

  it("refuses an opaque origin", () => {
    expect(velmEmbedOrigin({ origin: "null" })).toBeNull();
    expect(velmEmbedOrigin({ origin: "" })).toBeNull();
    expect(velmEmbedOrigin({ origin: "tauri://localhost" })).toBe("tauri://localhost");
  });
});

describe("files Velm asks the app to save", () => {
  it("reads a save request, with its bytes as they came", () => {
    const bytes = Uint8Array.from([0x89, 0x50, 0x4e, 0x47]).buffer;
    expect(
      readVelmFrameMessage({
        type: "velm:save-file",
        protocol: 1,
        id: "file-1",
        name: "Plan.png",
        mime: "image/png",
        bytes,
      }),
    ).toEqual({ type: "save-file", id: "file-1", file: { name: "Plan.png", mime: "image/png", bytes } });
  });

  it("keeps the id of a request whose file is unusable, so it can be answered", () => {
    const big = { byteLength: VELM_SAVE_BYTES_LIMIT + 1 };
    Object.setPrototypeOf(big, ArrayBuffer.prototype);
    for (const bytes of [undefined, [1, 2], new Uint8Array(2), "AAEC", big]) {
      expect(
        readVelmFrameMessage({ type: "velm:save-file", protocol: 1, id: "f", name: "x", mime: "x/y", bytes }),
      ).toEqual({ type: "save-file", id: "f", file: null });
    }
    for (const id of [undefined, "", 7, "x".repeat(129)]) {
      expect(readVelmFrameMessage({ type: "velm:save-file", protocol: 1, id, bytes: new ArrayBuffer(1) })).toBeNull();
    }
  });

  it("offers only a file name that every system takes", () => {
    const cases: [unknown, string][] = [
      ["Plan ✨ 计划.svg", "Plan ✨ 计划.svg"],
      ["../../etc/passwd", "etc passwd"],
      ["C:\\Users\\x\\Plan.png", "C Users x Plan.png"],
      [".hidden.csv", "hidden.csv"],
      ["  Plan.pdf . ", "Plan.pdf"],
      ["a\u0000b\u0085c\td.png", "a b c d.png"],
      ['what?"*<>|.png', "what .png"],
      ["CON.velm", "Velm CON.velm"],
      ["", "Velm export"],
      [null, "Velm export"],
      ["...", "Velm export"],
    ];
    for (const [name, wanted] of cases) {
      expect(velmSaveName(name)).toBe(wanted);
      expect(isVelmSaveFileName(velmSaveName(name))).toBe(true);
    }
    const long = velmSaveName(`${"é".repeat(300)}.velm`);
    expect(long).toHaveLength(200);
    expect(long.endsWith(".velm")).toBe(true);
    const emoji = velmSaveName("😀".repeat(150));
    expect(emoji.length).toBeLessThanOrEqual(200);
    expect(emoji).toBe("😀".repeat(100));
    expect(isVelmSaveFileName(emoji)).toBe(true);
    expect(velmSaveName(`a${"😀".repeat(150)}`)).toBe(`a${"😀".repeat(99)}`);
    expect(isVelmSaveFileName(velmSaveName(`${"x".repeat(199)}. .png`))).toBe(true);
  });

  it("passes on a bare media type, else a byte stream", () => {
    expect(velmSaveMime("text/csv;charset=utf-8")).toBe("text/csv");
    expect(velmSaveMime("Image/SVG+XML")).toBe("image/svg+xml");
    expect(velmSaveMime("not a type")).toBe("application/octet-stream");
    expect(velmSaveMime(undefined)).toBe("application/octet-stream");
  });

  it("answers a save, and says in init when the app saves files", () => {
    expect(velmFileSavedMessage("file-1", { saved: true })).toEqual({
      type: "velm:file-saved",
      protocol: 1,
      id: "file-1",
      saved: true,
    });
    expect(velmFileSavedMessage("cancel", { saved: false })).toEqual({
      type: "velm:file-saved",
      protocol: 1,
      id: "cancel",
      saved: false,
    });
    expect(velmFileSavedMessage("blank", { saved: false, error: " \n " })).not.toHaveProperty("error");
    expect(velmFileSavedMessage("failed", { saved: false, error: "EACCES:\npermission denied" })).toMatchObject({
      saved: false,
      error: "EACCES: permission denied",
    });
    const long = velmFileSavedMessage("long", { saved: false, error: `${"x".repeat(299)}😀 more` });
    expect(long).toMatchObject({ error: "x".repeat(299) });
    const connection = { apiBase: "http://127.0.0.1:41234", token: "a".repeat(64) };
    expect(velmInitMessage(connection, theme, true)).toMatchObject({ type: "velm:init", files: "host" });
    expect(velmInitMessage(connection, theme)).not.toHaveProperty("files");
  });
});
