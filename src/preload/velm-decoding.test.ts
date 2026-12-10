// @vitest-environment node

import { velmOffStatus } from "@codebot/contracts/ipc";
import { describe, expect, it } from "vitest";
import {
  decodeVelmBoardSummaries,
  decodeVelmConnectInfo,
  decodeVelmFileSaved,
  decodeVelmFlushAccepted,
  decodeVelmFlushRequest,
  decodeVelmOpenedBoard,
  decodeVelmPendingOpen,
  decodeVelmPendingOpenOrNull,
  decodeVelmStatus,
} from "./velm-decoding";

const COMMON = {
  enabled: true,
  supported: true,
  restarts: 0,
  lastProblem: null,
  dataDir: "/Users/ada/Library/Application Support/CodeBot/velm",
  webDir: null,
  binary: { path: "/Applications/OpenBot Code.app/Contents/Resources/bin/velmd", source: "bundled" },
};
const RUNNING = {
  ...COMMON,
  state: "running",
  port: 51_234,
  url: "http://127.0.0.1:51234",
  version: "0.4.0",
  pid: 4242,
  generation: 2,
};
const CONNECTION = {
  url: "http://127.0.0.1:51234",
  origin: "http://127.0.0.1:51234",
  port: 51_234,
  token: "0123456789abcdef".repeat(4),
  generation: 2,
  version: "0.4.0",
};

describe("Velm decoders", () => {
  it.each([
    ["off", velmOffStatus("VELM_DISABLED", "Velm is off. Set CODEBOT_VELM=1 to turn it on.")],
    ["not on this system", velmOffStatus("VELM_UNSUPPORTED", "Velm is not available on linux yet.")],
    ["stopped", { ...COMMON, state: "stopped" }],
    ["starting", { ...COMMON, state: "starting", restarting: false }],
    ["restarting after a failure", { ...COMMON, state: "starting", restarting: true, restarts: 2 }],
    ["running", RUNNING],
    ["running with an unknown version", { ...RUNNING, version: null }],
    [
      "failed",
      {
        ...COMMON,
        state: "failed",
        code: "VELMD_NOT_FOUND",
        message: "velmd was not found.",
        lastProblem: { code: "VELMD_NOT_FOUND", message: "velmd was not found." },
        binary: null,
      },
    ],
    [
      "running after an HTTP problem",
      { ...RUNNING, lastProblem: { code: "VELMD_HTTP", message: "velmd answered 500", status: 500 } },
    ],
  ])("reads a %s status", (_name, status) => {
    expect(decodeVelmStatus(status)).toEqual(status);
  });

  it.each([
    ["an unknown state", { ...COMMON, state: "paused" }],
    ["a disabled status with another code", { ...COMMON, state: "disabled", code: "VELMD_EXITED", message: "x" }],
    ["a running status on another computer", { ...RUNNING, url: "http://10.0.0.2:51234" }],
    ["a running status over https", { ...RUNNING, url: "https://127.0.0.1:51234" }],
    ["a running status with a path", { ...RUNNING, url: "http://127.0.0.1:51234/api" }],
    ["a running status without a port", { ...RUNNING, port: 0 }],
    ["a status without its diagnostics", { state: "stopped" }],
    ["an unknown binary source", { ...COMMON, state: "stopped", binary: { path: "/bin/velmd", source: "system" } }],
    ["an unknown problem code", { ...COMMON, state: "failed", code: "SOMETHING", message: "x" }],
    ["a very long message", { ...COMMON, state: "failed", code: "VELMD_EXITED", message: "x".repeat(20_000) }],
    ["a negative restart count", { ...COMMON, state: "stopped", restarts: -1 }],
  ])("refuses %s", (_name, status) => {
    expect(() => decodeVelmStatus(status)).toThrow("Invalid Velm status.");
  });

  it("reads the connection the Velm iframe needs, and nothing that points away from this computer", () => {
    expect(decodeVelmConnectInfo(CONNECTION)).toEqual(CONNECTION);
    expect(decodeVelmConnectInfo({ ...CONNECTION, version: null })).toEqual({ ...CONNECTION, version: null });
    for (const broken of [
      { ...CONNECTION, url: "http://example.com:51234", origin: "http://example.com:51234" },
      { ...CONNECTION, url: "http://ada:pw@127.0.0.1:51234", origin: "http://ada:pw@127.0.0.1:51234" },
      { ...CONNECTION, origin: "http://127.0.0.1:1" },
      { ...CONNECTION, port: 1 },
      { ...CONNECTION, token: "short" },
      { ...CONNECTION, token: `${"a".repeat(32)} ${"b".repeat(31)}` },
      { ...CONNECTION, token: "a".repeat(513) },
      { ...CONNECTION, generation: -1 },
      { ...CONNECTION, token: undefined },
    ]) {
      expect(() => decodeVelmConnectInfo(broken)).toThrow("Invalid Velm connection.");
    }
  });

  it("reads board lists, opened boards and open requests", () => {
    const rows = [
      { id: "plan", title: "Plan", items: 3, modified: 1_765_300_000_000 },
      { id: "plan-2", title: "", items: 0, modified: 0 },
    ];
    expect(decodeVelmBoardSummaries(rows)).toEqual(rows);
    expect(decodeVelmBoardSummaries([])).toEqual([]);
    for (const broken of [
      [{ ...rows[0], id: "" }],
      [{ ...rows[0], id: "a\nb" }],
      [{ ...rows[0], id: "x".repeat(1_025) }],
      [{ ...rows[0], items: -1 }],
      [{ ...rows[0], modified: 1.5 }],
      Array.from({ length: 10_001 }, () => rows[0]),
      { rows },
    ]) {
      expect(() => decodeVelmBoardSummaries(broken)).toThrow("Invalid Velm board list.");
    }

    const opened = { id: "plan b", title: "Plan B", path: "boards.html?board=plan%20b" };
    expect(decodeVelmOpenedBoard(opened)).toEqual(opened);
    for (const path of [
      "/velm/boards.html",
      "https://example.com/boards.html",
      "../boards.html",
      "boards.html#board=x",
      "javascript:alert(1)",
      "boards.html?board=a b",
    ]) {
      expect(() => decodeVelmOpenedBoard({ ...opened, path })).toThrow("Invalid Velm board.");
    }

    expect(decodeVelmPendingOpen({ id: "plan", title: "Plan" })).toEqual({ id: "plan", title: "Plan" });
    expect(decodeVelmPendingOpenOrNull(null)).toBeNull();
    expect(() => decodeVelmPendingOpen(null)).toThrow("Invalid Velm open request.");
    expect(() => decodeVelmPendingOpenOrNull({ id: 7, title: "x" })).toThrow("Invalid Velm open request.");
  });

  it("reads flush requests and answers", () => {
    expect(decodeVelmFlushRequest({ id: 3 })).toEqual({ id: 3 });
    for (const broken of [{ id: 1.5 }, { id: -1 }, { id: "3" }, {}]) {
      expect(() => decodeVelmFlushRequest(broken)).toThrow("Invalid Velm flush request.");
    }
    expect(decodeVelmFlushAccepted({ accepted: false })).toEqual({ accepted: false });
    expect(() => decodeVelmFlushAccepted({ accepted: "yes" })).toThrow("Invalid Velm flush answer.");
  });

  it("reads the answer to a file save", () => {
    expect(decodeVelmFileSaved({ saved: true })).toEqual({ saved: true });
    expect(decodeVelmFileSaved({ saved: false })).toEqual({ saved: false });
    for (const broken of [{}, { saved: "yes" }, null, { saved: 1 }]) {
      expect(() => decodeVelmFileSaved(broken)).toThrow("Invalid Velm save answer.");
    }
  });
});
