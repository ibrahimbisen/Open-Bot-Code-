// biome-ignore-all lint: QA fixture recorder, run by hand with bun; it feeds loose JSON to the code under test.
// QA-RT recorder: runs the REAL TypeScript TurnLifecycle through the RT-C whole-turn harness
// (crates/runtime/tools/record-whole-turn.ts) with QA scenarios instead of the RT-C ones, and writes
// tests/fixtures/qa-whole-turn.json. Replayed by tests/qa_turn_lifecycle.rs.
// The harness is reused unchanged: its scenario module is swapped with bun's mock.module, and its output path is
// redirected, so the RT-C fixture is never touched.
// Focus: cancellation mid-turn, overlapping turns on one thread, steers during tool calls, huge and unicode outputs,
// error texts, timestamps with more than millisecond precision.
// Run from the repo root:  bun crates/runtime/tests/qa_record_whole_turn.ts
import { mock } from "bun:test";
import * as fs from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const tools = join(here, "..", "tools");
const target = join(here, "fixtures", "qa-whole-turn.json");
const realWrite = fs.writeFileSync;
mock.module("node:fs", () => ({
  ...fs,
  default: { ...fs, writeFileSync: redirect },
  writeFileSync: redirect,
}));
function redirect(path: any, data: any, ...rest: any[]) {
  const name = String(path);
  return realWrite(name.includes("whole-turn") ? target : name, data, ...rest);
}

function qaScenarios(h: any) {
  const { add, config, delivery, userMessage, baseSnapshot, queue, fail, N, T, started, completed, itemStarted, itemCompleted, delta, errorEvent, message, command } = h;
  const tool = (id: string, status = "completed", extra: any = {}) => command(id, "npm test", status, extra);

  // ------------------------------------------------------------ cancellation mid-turn
  {
    const cfg = config();
    add("qa-interrupt-mid-tool", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", tool("cmd1", "inProgress")), dt: 5 },
      { api: "interruptTurnsOf", client: "c1", dt: 20 },
      { n: itemCompleted(cfg, "t1", tool("cmd1", "failed", { exitCode: 130 })), dt: 5 },
      { n: completed(cfg, "t1", "interrupted"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-interrupt-mid-tool-recoverable", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", tool("cmd1", "inProgress")), dt: 5 },
      { api: "interruptTurnsOf", client: "c1", keepRecoverable: true, dt: 20 },
      { n: completed(cfg, "t1", "interrupted"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-interrupt-mid-stream", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", message("msg1", "")), dt: 5 },
      { n: delta(cfg, "t1", "msg1", "Half an ans"), dt: 5 },
      { api: "interruptTurnsOf", client: "c1", dt: 5 },
      { n: delta(cfg, "t1", "msg1", "wer that came late"), dt: 5 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Half an answer that came late")), dt: 5 },
      { n: completed(cfg, "t1", "interrupted"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-interrupt-then-next-turn", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", tool("cmd1", "inProgress")), dt: 5 },
      { api: "interruptTurnsOf", client: "c1", dt: 5 },
      { n: started(cfg, "t2"), dt: 50 },
      { n: itemCompleted(cfg, "t2", message("msg2", "Fresh start.")), dt: 5 },
      { n: completed(cfg, "t2"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-forget-agent-mid-turn", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", tool("cmd1", "inProgress")), dt: 5 },
      { api: "forgetAgent", args: ["a1"], dt: 5 },
      { n: itemCompleted(cfg, "t1", tool("cmd1")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-settle-orphan-while-running", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", message("msg1", "")), dt: 5 },
      { n: delta(cfg, "t1", "msg1", "partial"), dt: 5 },
      { api: "settleOrphanedTurn", args: ["a1", "ext-a1", "t1", "interrupted"], dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }

  // ------------------------------------------------------------ overlapping turns on one thread
  {
    const d2 = delivery("d2", "Second request", { status: "running", turnId: "t2" });
    const cfg = config({
      returns: { "mailbox.findDeliveriesByTurn": ([, turn]: any) => (turn === "t2" ? [d2] : [delivery("d1", "Please fix the bug", { status: "running", turnId: "t1" })]) },
    });
    add("qa-two-turns-overlap", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", tool("cmd1", "inProgress")), dt: 5 },
      { n: started(cfg, "t2"), dt: 5 },
      { n: itemCompleted(cfg, "t1", tool("cmd1")), dt: 5 },
      { n: itemCompleted(cfg, "t2", message("msg2", "Second answer")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
      { n: completed(cfg, "t2"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-duplicate-started", cfg, [
      { n: started(cfg, "t1") },
      { n: started(cfg, "t1"), dt: 5 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Once.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-duplicate-completed", cfg, [
      { n: started(cfg, "t1") },
      { n: itemCompleted(cfg, "t1", message("msg1", "Done.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-completed-unknown-turn", cfg, [
      { n: completed(cfg, "t7") },
      { n: itemCompleted(cfg, "t7", message("msg7", "Who am I?")), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-events-after-complete", cfg, [
      { n: started(cfg, "t1") },
      { n: itemCompleted(cfg, "t1", message("msg1", "Done.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
      { n: itemStarted(cfg, "t1", message("msg2", "")), dt: 5 },
      { n: delta(cfg, "t1", "msg2", "ghost"), dt: 5 },
      { n: itemCompleted(cfg, "t1", message("msg2", "ghost")), dt: 5 },
      { n: errorEvent(cfg, "t1", "late error"), dt: 5 },
    ]);
  }

  // ------------------------------------------------------------ steers during tool calls
  {
    const cfg = config();
    add("qa-unread-steer-during-tool", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", tool("cmd1", "inProgress")), dt: 5 },
      { n: N("codebot/unread-steers", { threadId: T(cfg), turnId: "t1", unreadSteers: ["d2", "d3"] }), dt: 5 },
      { n: itemCompleted(cfg, "t1", tool("cmd1")), dt: 5 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Done.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-unread-steer-unknown-turn", cfg, [
      { n: started(cfg, "t1") },
      { n: N("codebot/unread-steers", { threadId: T(cfg), turnId: "t9", unreadSteers: ["d2"] }), dt: 5 },
      { n: N("codebot/unread-steers", { threadId: T(cfg), turnId: "t1", unreadSteers: [] }), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-user-message-item-mid-tool", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", tool("cmd1", "inProgress")), dt: 5 },
      { n: itemCompleted(cfg, "t1", { type: "userMessage", id: "um1", content: [{ type: "text", text: "Also check the docs ✅" }] }), dt: 5 },
      { n: itemCompleted(cfg, "t1", tool("cmd1")), dt: 5 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Checked both.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }

  // ------------------------------------------------------------ huge and unicode output
  {
    const cfg = config({ text: "Schreib was 🎉 — 日本語 — مرحبا" });
    const parts = ["😀", "é ", "مرحبا ", " line ", "tab\there ", "𝔘𝔫𝔦𝔠𝔬𝔡𝔢", "\u0000nul"];
    add("qa-unicode-stream", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", message("msg1", "")), dt: 5 },
      ...parts.map((p) => ({ n: delta(cfg, "t1", "msg1", p), dt: 3 })),
      { n: itemCompleted(cfg, "t1", message("msg1", parts.join(""), "final_answer")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    const big = "Zeile 🎉 mit Umlauten äöü und 漢字. ".repeat(12000);
    add("qa-huge-answer", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", message("msg1", "")), dt: 5 },
      { n: delta(cfg, "t1", "msg1", big.slice(0, 200000)), dt: 5 },
      { n: itemCompleted(cfg, "t1", message("msg1", big)), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config({ hasStepDetail: true });
    const out = "ok ✓ 🧪 ".repeat(150000);
    add("qa-huge-command-output", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", command("cmd1", "echo 'héllo wörld 🎉' && cat 日本.txt", "inProgress")), dt: 5 },
      { n: itemCompleted(cfg, "t1", command("cmd1", "echo 'héllo wörld 🎉' && cat 日本.txt", "completed", { aggregatedOutput: out })), dt: 5 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Ran it.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-whitespace-only-answer", cfg, [
      { n: started(cfg, "t1") },
      { n: itemCompleted(cfg, "t1", message("msg1", " ﻿  　\n\t")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-zero-width-answer", cfg, [
      { n: started(cfg, "t1") },
      { n: itemCompleted(cfg, "t1", message("msg1", "​‌‍⁠᠎")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    const long = "x".repeat(399);
    add("qa-error-utf16-400-boundary", cfg, [
      { n: started(cfg, "t1") },
      { n: errorEvent(cfg, "t1", `${long}🎉`), dt: 5 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-error-unicode-text", cfg, [
      { n: started(cfg, "t1") },
      { n: errorEvent(cfg, "t1", "Fehler: Die Verbindung wurde getrennt — 接続が切断されました 💥"), dt: 5 },
      { n: completed(cfg, "t1", "failed", { error: { message: "Fehler: Die Verbindung wurde getrennt — 接続が切断されました 💥" } }), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-error-will-retry-then-success", cfg, [
      { n: started(cfg, "t1") },
      { n: errorEvent(cfg, "t1", "stream disconnected before completion", {}, { willRetry: true }), dt: 5 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Recovered.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    const step = (text: string, status: string) => ({ step: text, status });
    add("qa-plan-unicode-long", cfg, [
      { n: started(cfg, "t1") },
      {
        n: N("turn/plan/updated", {
          threadId: T(cfg),
          turnId: "t1",
          explanation: "Plan 📋 ".repeat(400),
          plan: [step("é".repeat(2500), "completed"), step("Schritt 2 🎯\nzweite Zeile", "inProgress"), step("   ", "pending"), step("日本".repeat(1500), "pending")],
        }),
        dt: 5,
      },
      { n: itemCompleted(cfg, "t1", message("msg1", "Planned.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("qa-turn-progress-unicode", cfg, [
      { n: started(cfg, "t1") },
      { n: N("codebot/turn-progress", { threadId: T(cfg), turnId: "t1", detail: "Lese Datei «ü.txt» 📄 ".repeat(100) }), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }

  // ------------------------------------------------------------ timestamps
  {
    const cfg = config();
    const d = delivery("d1", "Please fix the bug", { status: "starting", createdAt: "2025-12-31T23:59:50.123456Z" });
    cfg.startingDeliveries = [d];
    add("qa-created-at-microseconds", cfg, [
      { n: started(cfg, "t1"), dt: 10 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Done.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    const d = delivery("d1", "Please fix the bug", { status: "starting", createdAt: "2025-12-31T23:59:50Z" });
    cfg.startingDeliveries = [d];
    add("qa-created-at-no-fraction", cfg, [
      { n: started(cfg, "t1"), dt: 10 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Done.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    const d = delivery("d1", "Please fix the bug", { status: "starting", createdAt: "2025-12-31T23:59:50.1+01:00" });
    cfg.startingDeliveries = [d];
    add("qa-created-at-offset", cfg, [
      { n: started(cfg, "t1"), dt: 10 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Done.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
}

mock.module(join(tools, "whole-turn-scenarios.ts"), () => ({ addScenarios: qaScenarios }));
mock.module(join(tools, "whole-turn-scenarios"), () => ({ addScenarios: qaScenarios }));
process.argv[2] = process.argv[2] ?? "qa-";
await import(join(tools, "record-whole-turn.ts"));
