// Records the real TS CuaDriverActionTap (src/main/cua-driver-action-tap.ts) for the Rust conformance test (tests/tap.rs).
// Each scenario is a list of steps: client bytes, driver bytes, or a new clock value. A fake driver server stands behind the tap;
// after every step the recorder waits briefly and notes lastAction / lastPointer. The result holds the bytes that reached the
// driver and the bytes that reached the client. Run from the repo root: bun crates/remote/tests/golden/record-tap.mjs
import { createHash } from "node:crypto";
import { mkdtempSync, writeFileSync } from "node:fs";
import { createServer, connect } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { CuaDriverActionTap } from "../../../../src/main/cua-driver-action-tap.ts";

const PNG = "A".repeat(262_148); // base64 of 196611 bytes; above MIN_COMPACTED_BASE64_CHARS
const BIG = `{"method":"call","name":"click","args":{"pad":"${"x".repeat(1_100_000)}`;
// Big strings are written as {{rep:<base64 of unit>:<count>}} so the fixture stays small; tests/tap.rs expands them the same way.
const rep = (unit, count) => `{{rep:${Buffer.from(unit).toString("base64")}:${count}}}`;
const expand = (text) => text.replace(/\{\{rep:([A-Za-z0-9+/=]+):(\d+)\}\}/g, (_, unit, count) => Buffer.from(unit, "base64").toString("utf8").repeat(Number(count)));
const quiet = { debug() {}, info() {}, warn() {}, error() {} };
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const j = (value) => JSON.stringify(value);
const call = (name, args) => `${j({ method: "call", name, args })}\n`;
const ok = (result) => `${j({ ok: true, result })}\n`;
const text = (value) => ({ type: "text", text: value });
const answer = (structuredContent, extra = "answer text") => ok({ content: [text(extra)], structuredContent });

const state = (windowId, width) => answer({ window_id: windowId, screenshot_width: width, elements: [] }, "tree");

const scenarios = [
  {
    name: "click-and-structured-copy",
    steps: [
      { t: "client", data: call("click", { pid: 4, window_id: 9, x: 5, y: 6 }) },
      { t: "client", data: call("get_window_state", { window_id: 9 }) },
      { t: "daemon", data: answer({ a: 1, b: [1, 2] }) },
      { t: "daemon", data: state(9, 800) },
      { t: "now", at: 1100 },
      { t: "client", data: call("click", { pid: 4, window_id: 9, x: 5, y: 6 }) },
      { t: "daemon", data: answer({ clicked: true }) },
      { t: "client", data: call("move_cursor", { x: 1.5, y: 2 }) },
      { t: "daemon", data: answer({ moved: true }) },
      { t: "client", data: call("scroll", { app: "Safari", x: 1, y: 2 }) },
      { t: "daemon", data: answer({}) },
      { t: "client", data: call("click", { pid: 3, x: 1, y: 2 }) },
      { t: "daemon", data: answer({ n: 1 }) },
      { t: "client", data: call("click", { window_id: 9, from_zoom: true, x: 1, y: 2 }) },
      { t: "daemon", data: answer({ n: 2 }) },
      { t: "client", data: call("click", { target: { window_id: 9, kind: "window" }, x: 3, y: 4 }) },
      { t: "daemon", data: answer({ n: 3 }) },
      { t: "client", data: call("click", { scope: "desktop", pid: 1, x: 3, y: 4 }) },
      { t: "daemon", data: answer({ n: 4 }) },
      { t: "client", data: call("click", { window_id: 77, x: 3, y: 4 }) },
      { t: "daemon", data: answer({ n: 5 }) },
    ],
  },
  {
    name: "run-steps",
    steps: [
      {
        t: "client",
        data: call("run_steps", {
          pid: 12,
          window_id: 3,
          steps: [
            { tool: "get_window_state", args: { window_id: 3 } },
            { click: { x: 4, y: 5 } },
            { tool: "scroll", x: 1, y: 2, wait_for: "x" },
            { tool: "click", args: { pid: 99, x: 7, y: 8 } },
            "junk",
            { a: {}, b: {} },
            { type_text: { text: "hi" } },
          ],
        }),
      },
      { t: "daemon", data: ok({ content: [text("steps")], structuredContent: { observation: { state: { window_id: 3, screenshot_width: 640 } }, ok: true } }) },
      { t: "client", data: call("click", { window_id: 3, x: 2, y: 2 }) },
      { t: "daemon", data: answer({ done: 1 }) },
      { t: "client", data: call("run_steps", { steps: [{ click: { window_id: 3, x: 9, y: 9 } }] }) },
      { t: "daemon", data: answer({ done: 2 }) },
    ],
  },
  {
    name: "tool-list-hides-cursor-tools",
    steps: [
      { t: "client", data: `${j({ method: "list" })}\n` },
      {
        t: "daemon",
        data: ok({
          tools: [
            { name: "click", input_schema: { properties: { delivery_mode: {} } } },
            { name: "set_agent_cursor_enabled", input_schema: {} },
            { name: "get_agent_cursor_state" },
            { name: "parallel_mouse_drag", input_schema: { properties: { delivery_mode: {} } } },
            { name: "type_text", input_schema: { properties: {} } },
          ],
        }),
      },
      { t: "client", data: call("click", { pid: 1, x: 1, y: 1 }) },
      { t: "daemon", data: answer({ x: 1 }) },
    ],
  },
  {
    name: "foreground-delivery-mode",
    foreground: true,
    steps: [
      { t: "client", data: call("click", { pid: 1, x: 1, y: 1 }) },
      { t: "daemon", data: answer({ before_list: 1 }) },
      { t: "client", data: `${j({ method: "list" })}\n` },
      {
        t: "daemon",
        data: ok({
          tools: [
            { name: "click", input_schema: { properties: { delivery_mode: {} } } },
            { name: "run_steps", input_schema: { properties: { delivery_mode: {} } } },
            { name: "set_agent_cursor_motion", input_schema: {} },
            { name: "parallel_mouse_drag", input_schema: { properties: { delivery_mode: {} } } },
            { name: "type_text", input_schema: { properties: {} } },
          ],
        }),
      },
      { t: "client", data: call("click", { pid: 1, x: 1, y: 1, delivery_mode: "background" }) },
      { t: "daemon", data: answer({ a: 1 }) },
      { t: "client", data: call("type_text", { pid: 1, text: "x" }) },
      { t: "daemon", data: answer({ a: 2 }) },
      {
        t: "client",
        data: call("run_steps", {
          steps: [{ click: { x: 1, delivery_mode: "background" } }, { tool: "click", delivery_mode: "x", args: {} }, "text", { type_text: { text: "a" } }],
        }),
      },
      { t: "daemon", data: answer({ a: 3 }) },
      { t: "client", data: `${j({ method: "sessions_list" })}\n` },
      { t: "daemon", data: `${j({ ok: true, result: { sessions: [] } })}\n` },
    ],
  },
  {
    name: "answer-rewrites",
    steps: [
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: `${j({ ok: false, error: "driver said no", exit_code: 3 })}\n` },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: `${j({ ok: false, error: "", exit_code: 3 })}\n` },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: `${j({ ok: false, error: "no code" })}\n` },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: ok({ content: [text("the real reason"), text("more")], isError: true }) },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: ok({ content: [text("because")], isError: true, structuredContent: { status: "bad", other: 1 } }) },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: ok({ content: [text("because")], isError: true, structuredContent: { message: "already" } }) },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: ok({ content: [text("fail text")], isError: true, structuredContent: { detail: 5 } }) },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: ok({ content: [text("x")], isError: true, structuredContent: null }) },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: ok({ content: [text("plain")] }) },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: answer({ already: 1 }, "structuredContent as JSON, copied by CodeBot for clients that show only text:\n{}") },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: `${j({ ok: true })}\n` },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: `${j({ ok: 5, result: { content: [], structuredContent: { z: 1 } } })}\n` },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: "not json at all structuredContent\n" },
    ],
  },
  {
    name: "element-addresses",
    steps: [
      { t: "client", data: call("get_window_state", { pid: 1 }) },
      {
        t: "daemon",
        data: answer({ snapshot_id: "s1", window_id: 2, _note: "n", elements: [{ element_index: 1 }, { element_index: 2 }], extra: true }),
      },
      { t: "client", data: call("get_window_state", { pid: 1 }) },
      {
        t: "daemon",
        data: answer({
          window_id: 2,
          _note: "n",
          elements: [
            { element_index: 10, element_token: "t10" },
            { element_index: 2, element_token: "t2" },
            { element_index: 1.5, element_token: "t15" },
            { element_index: 3 },
            { element_token: "x" },
            7,
          ],
        }),
      },
      { t: "client", data: call("get_window_state", { pid: 1 }) },
      { t: "daemon", data: answer({ elements: [], keep: "k", _note: "gone" }) },
      { t: "client", data: call("get_window_state", { pid: 1 }) },
      { t: "daemon", data: answer({ elements: [{ element_index: 1, element_token: "t" }], 5: "five", 1: "one", z: 1, "01": 2 }) },
    ],
  },
  {
    name: "repeated-and-binary-text",
    steps: [
      { t: "client", data: call("a", { pid: 1 }) },
      {
        t: "daemon",
        data: ok({
          content: [text(`tree ${rep("line of the tree ", 30)}`)],
          structuredContent: { tree: rep("line of the tree ", 30), short: "line", pic: `${rep("QUJD", 300)}==`, data_url: `data:image/png;base64,${rep("A", 2000)}`, near: rep("A", 1023), crlf: `${rep("QUJD", 300)}\r\n${"QUJD".repeat(5)}` },
        }),
      },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: answer({ emoji: rep("😀", 40_000), n: 1 }) },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: answer({ pad: rep("x", 65_493), tail: "😀😀" }) },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: answer({ pad: rep("x", 65_494), tail: "😀😀" }) },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: answer({ pad: rep("é", 65_535), tail: "ab" }) },
    ],
  },
  {
    name: "numbers-and-order",
    steps: [
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: `{"ok":true,"result":{"content":[],"structuredContent":{"f":2.0,"g":1e2,"i":0.1,"j":-0,"k":1.5e-7,"n":1e-6,"o":123456.789e3,"p":4.35,"m":[1e0,2.50]}}}\n` },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: `{"ok":true,"result":{"content":[],"structuredContent":{"h":1E21}}}\n` },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: `{"ok":true,"result":{"content":[],"structuredContent":{"big":9007199254740993}}}\n` },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: `{"ok":true,"result":{"content":[],"structuredContent":{"big":9007199254740991,"neg":-9007199254740991}}}\n` },
      { t: "client", data: call("a", { pid: 1 }) },
      { t: "daemon", data: `{"ok":true,"result":{"content":[],"structuredContent":{"b":1,"a":2,"b":3,"10":"x","9":"y","s":"\\u00e9\\u0001\\"\\\\/\\u2028"}}}\n` },
    ],
  },
  {
    name: "chunked-streams",
    steps: [
      { t: "client", data: '{"method":"call","name":"click",' },
      { t: "client", data: '"args":{"pid":8,"x":1,"y":2}}\n{"method":"call","name":"scroll","args":{"pid":9,"x":3,' },
      { t: "client", data: '"y":4}}\n' },
      { t: "daemon", data: '{"ok":true,"result":{"content":[{"type":"text","text":"a"}],' },
      { t: "daemon", data: '"structuredContent":{"q":1}}}\n{"ok":true,"result":{"content":[],' },
      { t: "daemon", data: '"structuredContent":{"r":2}}}\n' },
      // A two-byte character split between chunks.
      { t: "client", b64: Buffer.from(`${j({ method: "call", name: "click", args: { pid: 5, app: "é", x: 1, y: 1 } })}\n`).subarray(0, 56).toString("base64") },
      { t: "client", b64: Buffer.from(`${j({ method: "call", name: "click", args: { pid: 5, app: "é", x: 1, y: 1 } })}\n`).subarray(56).toString("base64") },
      { t: "daemon", data: answer({ split: true }) },
      { t: "client", data: "\n" },
      { t: "client", data: "not json\n" },
      { t: "client", data: "[1,2]\n" },
      { t: "client", data: `${j({ method: "call", name: 5 })}\n` },
      { t: "client", data: `${j({ method: "other" })}\n` },
      { t: "daemon", data: `${j({ ok: true, result: { a: 1 } })}\n` },
      { t: "daemon", data: `${j({ ok: true, result: { b: 2 } })}\n` },
      { t: "daemon", data: `${j({ ok: true, result: { c: 3 } })}\n` },
      { t: "daemon", data: `${j({ ok: true, result: { d: 4 } })}\n` },
      { t: "daemon", data: "extra line nobody asked for\n" },
    ],
  },
  {
    name: "oversized-request-is-skipped",
    steps: [
      { t: "client", gen: "big" },
      { t: "client", data: `tail"}}\n${call("click", { pid: 7, x: 1, y: 2 })}` },
      { t: "daemon", data: answer({ skipped: 1 }) },
      { t: "daemon", data: answer({ real: 2 }) },
    ],
  },
  {
    name: "oversized-request-foreground",
    foreground: true,
    steps: [
      { t: "client", gen: "big" },
      { t: "client", data: `tail"}}\n${call("click", { pid: 7, x: 1, y: 2 })}` },
      { t: "daemon", data: answer({ skipped: 1 }) },
      { t: "daemon", data: answer({ real: 2 }) },
    ],
  },
  {
    name: "accessibility-refusal",
    steps: [
      { t: "client", data: call("click", { pid: 1, x: 1, y: 1 }) },
      { t: "daemon", data: `${j({ ok: false, error: "AXError -25211 on the window" })}\n` },
      { t: "client", data: call("click", { pid: 1, x: 1, y: 1 }) },
      { t: "daemon", data: ok({ content: [text("kAXErrorAPIDisabled")], isError: true }) },
      { t: "client", data: call("click", { pid: 1, x: 1, y: 1 }) },
      { t: "daemon", data: answer({ note: "AXError -25211" }) },
    ],
  },
  {
    name: "png-compaction",
    compact: true,
    steps: [
      { t: "client", data: call("screenshot", { pid: 1 }) },
      { t: "daemon", gen: "png-answer" },
      { t: "client", data: call("screenshot", { pid: 1 }) },
      { t: "daemon", data: ok({ content: [{ type: "image", mimeType: "image/png", data: "QUJD" }, { type: "image", mimeType: "image/jpeg", data: rep("x", 300_000) }, text("t")] }) },
    ],
  },
];

function bytesOf(step) {
  if (step.gen === "big") return Buffer.from(BIG);
  if (step.gen === "png-answer")
    return Buffer.from(ok({ content: [{ type: "image", mimeType: "image/png", data: PNG }, { type: "image", mimeType: "image/png", data: "QUJD" }, text("shot")], structuredContent: { w: 1 } }));
  if (step.b64) return Buffer.from(step.b64, "base64");
  return Buffer.from(expand(step.data));
}

// Short texts are kept as they are; long ones as length and SHA-256 (of the UTF-8 bytes).
const summary = (text) =>
  text.length <= 20_000 ? { text } : { length: Buffer.byteLength(text), sha256: createHash("sha256").update(text).digest("hex"), head: text.slice(0, 200), tail: text.slice(-200) };

async function record(scenario) {
  const dir = mkdtempSync(join(tmpdir(), "tap-golden-"));
  const upstreamPath = join(dir, "up.sock");
  const tapPath = join(dir, "tap.sock");
  const upstreamChunks = [];
  let driver = null;
  const server = createServer((socket) => {
    driver = socket;
    socket.on("data", (chunk) => upstreamChunks.push(chunk));
    socket.on("error", () => {});
  });
  await new Promise((resolve) => server.listen(upstreamPath, resolve));
  let clock = 1000;
  const compact = scenario.compact ? (png) => Buffer.from(`JPEG${png.length}`) : null;
  const tap = new CuaDriverActionTap(() => clock, quiet, compact, scenario.foreground === true);
  let toolCalls = 0;
  let refused = 0;
  tap.onToolCall(() => {
    toolCalls += 1;
  });
  tap.onAccessibilityRefused(() => {
    refused += 1;
  });
  await Effect.runPromise(tap.listen({ upstream: upstreamPath, tap: tapPath }));
  const clientChunks = [];
  const client = connect(tapPath);
  client.on("data", (chunk) => clientChunks.push(chunk));
  client.on("error", () => {});
  await new Promise((resolve) => client.once("connect", resolve));
  await sleep(80);
  const after = [];
  for (const step of scenario.steps) {
    if (step.t === "now") clock = step.at;
    else if (step.t === "client") client.write(bytesOf(step));
    else driver.write(bytesOf(step));
    await sleep(step.gen === "big" ? 150 : 40);
    after.push({ action: tap.lastAction(1e12), pointer: tap.lastPointer(1e12) });
  }
  await sleep(100);
  const out = {
    name: scenario.name,
    foreground: scenario.foreground === true,
    compact: scenario.compact === true,
    steps: scenario.steps,
    after,
    toolCalls,
    refused,
    upstream: summary(Buffer.concat(upstreamChunks).toString("utf8")),
    client: summary(Buffer.concat(clientChunks).toString("utf8")),
  };
  client.destroy();
  await Effect.runPromise(tap.close());
  await new Promise((resolve) => server.close(resolve));
  return out;
}

const recorded = [];
for (const scenario of scenarios) recorded.push(await record(scenario));
writeFileSync(new URL("./golden-tap.json", import.meta.url), `${JSON.stringify({ scenarios: recorded }, null, 1)}\n`);
console.log(`recorded ${recorded.length} scenarios`);
