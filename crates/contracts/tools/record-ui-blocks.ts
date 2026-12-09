// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/ui-blocks.json from the REAL packages/contracts/src/ui-blocks.ts: random specs (valid ones
// and broken ones), responses, stored blocks, plain answers and preview edits, with the result of every exported
// function. Run from the repo root:  bun crates/contracts/tools/record-ui-blocks.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import * as ui from "../../../packages/contracts/src/ui-blocks";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

function rng(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const r = rng(20261209);
const pick = <T>(l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;
const chance = (p: number) => r() < p;
const int = (lo: number, hi: number) => lo + Math.floor(r() * (hi - lo + 1));
const clone = (v: any) => (v === undefined ? null : JSON.parse(JSON.stringify(v)));

// Each case draws with a noise level: at 0 every value comes from the good pools, so most specs are valid; a
// higher noise mixes in values that break one rule (bad ids, blank labels, values over a limit, wrong types).
let noise = 0;
const GOOD_IDS = ["a", "b", "go", "stop", "1", "2", "10", "x.y", "a:b", "z-9", "edit_preview", "k".repeat(64), "c", "d"];
const BAD_IDS = ["_hidden", "botId", "bad id", "", "édit", "k".repeat(65), 7];
const GOOD_LABELS = ["Yes", "No", " Maybe ", "Go ahead", "Cancel", "Delete everything", "Später", "🚀 Launch", "日本語", "a, b", "x;y", "L".repeat(120), "Option A", "Option B", "Option C", "Ok"];
const BAD_LABELS = ["", "   ", "\u00a0", "L".repeat(121), "yes", "option a", 4];
const GOOD_TEXTS = ["Deploy now?", "Pick one", "Fill in", "T".repeat(200), "Résumé ✓", "Line 1\nLine 2", "😀".repeat(60), "\ufeff title \ufeff"];
const BAD_TEXTS = ["", "  ", "T".repeat(201), null];
const good = <T>(goodPool: readonly T[], badPool: readonly any[]): any => (chance(noise) ? pick(badPool) : pick(goodPool));
const id = () => good(GOOD_IDS, BAD_IDS);
const label = () => good(GOOD_LABELS, BAD_LABELS);
const text = () => good(GOOD_TEXTS, BAD_TEXTS);
const count = (goodCounts: number[], badCounts: number[]) => good(goodCounts, badCounts);
const IDS = [...GOOD_IDS, ...BAD_IDS];
const LABELS = [...GOOD_LABELS, ...BAD_LABELS];

function maybe<T>(p: number, make: () => T): T | undefined {
  return chance(p) ? make() : undefined;
}
function set(o: any, k: string, v: any) {
  if (v !== undefined) o[k] = v;
}
function action() {
  const a: any = { id: id(), label: label() };
  set(a, "style", maybe(0.5, () => good(["primary", "secondary", "ghost", "danger"], ["loud", 3])));
  set(a, "confirm", maybe(0.3, () => good([true, false], ["yes"])));
  return a;
}
function confirmField() {
  if (chance(0.5)) {
    const f: any = { label: label(), select: good(["env", "region", "1", "mode"], ["action", "_x"]) };
    f.options = Array.from({ length: count([1, 2, 3, 6], [0, 51]) }, () => label());
    if (chance(noise / 3)) delete f.options;
    return f;
  }
  return { label: label(), value: good(["prod", "", "   ", "v"], ["v".repeat(2001), 5]) };
}
function confirm() {
  const s: any = { type: "confirm", title: text() };
  s.actions = Array.from({ length: count([1, 2, 2, 3, 4], [0, 5]) }, action);
  set(s, "danger", maybe(0.4, () => good([true, false], [1])));
  set(s, "confirmHold", maybe(0.3, () => good([400, 3000, 1200], [399, 3001, 1200.5, "800"])));
  if (chance(0.6)) s.fields = Array.from({ length: count([0, 1, 2, 3], [9]) }, confirmField);
  set(s, "preview", maybe(0.5, () => good(["diff --git a b", "Dear team,\nhello", "P"], ["", "  ", "p".repeat(8001)])));
  return s;
}
function quick() {
  const s: any = { type: "quick_replies", options: Array.from({ length: count([1, 2, 3, 6, 8], [0, 9]) }, () => ({ id: id(), label: label() })) };
  set(s, "title", maybe(0.5, () => text()));
  set(s, "allowText", maybe(0.4, () => good([true, false], ["no"])));
  return s;
}
function choice() {
  const s: any = { type: "choice", title: text() };
  s.options = Array.from({ length: count([1, 2, 3, 5, 6, 8], [0, 21]) }, () => {
    const o: any = { id: id(), label: label() };
    set(o, "meta", maybe(0.4, () => good(["$5", "fast", "m".repeat(60)], ["", "m".repeat(61)])));
    set(o, "selected", maybe(0.2, () => good([true, false], ["y"])));
    return o;
  });
  set(s, "multiple", maybe(0.5, () => good([true, false, true], [0])));
  set(s, "submit", maybe(0.3, () => good(["Send"], ["", "S".repeat(121)])));
  return s;
}
function formField() {
  const kind = good(["text", "textarea", "select", "segmented", "date"], ["number"]);
  const f: any = { id: good(["name", "email", "1", "0", "07", "key", "scope", "when", "notes", "location"], ["_x", "bad id"]), kind };
  if (kind === "select" || kind === "segmented") {
    f.options = Array.from({ length: count([1, 2, 3, 6], [0, 7, 51]) }, () => label());
    set(f, "label", maybe(0.6, () => label()));
    set(f, "value", maybe(0.4, () => (chance(1 - noise) ? f.options[0] : "nope")));
  } else if (kind === "date") {
    f.label = label();
    set(f, "value", maybe(0.5, () => good(["2026-12-09", "2024-02-29", "0000-01-01"], ["2023-02-29", "2026-13-01", "26-1-1", ""])));
  } else {
    f.label = label();
    set(f, "placeholder", maybe(0.4, () => good(["e.g. Ada"], ["", "P".repeat(121)])));
    const secret = maybe(0.3, () => good([true, false], ["yes"]));
    if (secret !== true || chance(noise)) set(f, "value", maybe(0.3, () => good(["preset", ""], ["v".repeat(8001)])));
    set(f, "secret", secret);
  }
  set(f, "required", maybe(0.4, () => good([true, false], ["y"])));
  return f;
}
function form() {
  const s: any = { type: "form", title: text(), fields: Array.from({ length: count([1, 2, 3, 4, 5], [0, 21]) }, formField) };
  set(s, "submit", maybe(0.4, () => good(["Save"], ["", "S".repeat(121)])));
  return s;
}
function anySpec(): any {
  noise = pick([0, 0, 0, 0, 0.03, 0.1, 0.4]);
  const spec = pick([confirm, quick, choice, form, confirm, choice, form])();
  if (chance(noise / 5)) spec.type = pick(["table", 1, undefined]);
  if (chance(noise / 10)) return pick([null, [], "confirm", 7]);
  if (chance(0.004)) spec.padding = "x".repeat(64_000);
  return spec;
}

const ANSWERS = ["Yes", "yes", " YES ", "no", "Option A", "option b", "Option A, Option B", "Option A;Option C\nOption B", "a", "1", "", "  ", "Go ahead", "prod", "2026-12-09", " 2026-12-09 ", "zzz", "Cancel", "a, zzz"];
function answersFor(spec: any): Record<string, string[]> {
  const questions = (() => {
    try {
      return ui.uiBlockFallbackQuestions(spec) ?? [];
    } catch {
      return [];
    }
  })();
  const answers: Record<string, string[]> = {};
  for (const q of questions) {
    if (!chance(0.75)) continue;
    const opts = (q.options ?? []).map((o) => o.label);
    answers[q.id] = Array.from({ length: pick([0, 1, 1, 1, 2]) }, () => (opts.length && chance(0.6) ? pick(opts) : pick(ANSWERS)));
  }
  if (chance(0.15)) answers[pick(["extra", "action", "reply"])] = [pick(ANSWERS)];
  if (chance(0.2)) answers._preview = pick([["Edited text"], [""], ["a", "b"], ["p".repeat(8001)], [spec?.preview ?? "same"]]);
  return answers;
}

function responseFor(spec: any): any {
  const kind = noise === 0 && chance(0.7) ? pick(["valid", "valid", "valid", "text"]) : pick(["valid", "valid", "text", "random", "random"]);
  if (kind === "text") return chance(0.8) ? { actionId: "_text", text: pick(["typed", "", "  ", "t".repeat(8001)]) } : { actionId: "_text", text: "x", values: {} };
  if (kind === "valid") {
    const answers = answersFor(spec);
    try {
      const read = ui.uiBlockResponseFromAnswers(spec, answers);
      if (read) return read;
    } catch {}
  }
  const actionId = pick(["submit", "go", "a", "1", "stop", "edit_preview", "nope", ...(spec?.actions ?? []).map((a: any) => a?.id), ...(spec?.options ?? []).map((o: any) => o?.id)]);
  const response: any = { actionId };
  if (chance(0.6)) {
    const values: any = {};
    const keys = ["selected", "env", "region", "name", "1", "0", "email", "when", "key", "bad key", "scope"];
    for (let i = int(0, 3); i > 0; i--) {
      const k = pick(keys);
      values[k] = k === "selected" ? Array.from({ length: int(0, 3) }, () => pick(["a", "b", "go", "1", "2", "zz", "a"])) : pick(["prod", "", "Yes", "Option A", "2026-12-09", "x".repeat(8001), 3, ["a"]]);
    }
    response.values = values;
  }
  if (chance(0.1)) response.text = "stray";
  if (chance(0.005)) response.pad = "x".repeat(16_000);
  return response;
}

function stateFor(spec: any): any {
  const state: any = { status: good(["pending", "answered", "expired", "closed"], ["gone"]) };
  if (chance(0.6)) state.response = responseFor(spec);
  set(state, "respondedBy", maybe(0.3, () => good([{ id: "u1", name: "Ada" }, { id: "u4", name: "" }], [{ id: "", name: "x" }, { id: "u2", name: "N".repeat(121) }, { id: "u3" }])));
  set(state, "respondedAt", maybe(0.4, () => good(["2026-12-09T10:00:00.000Z"], ["", "t".repeat(161)])));
  set(state, "outcome", maybe(0.3, () => good(["Yes", "o".repeat(300)], ["", "o".repeat(301)])));
  const actionIds = (spec?.actions ?? []).map((a: any) => a?.id);
  set(state, "autoAnswer", maybe(0.3, () => ({ actionId: actionIds.length && chance(1 - noise) ? pick(actionIds) : pick(["go", "a", "1", "stop", "_x"]), at: good(["2026-12-09T10:00:00.000Z", "2026-12-09", "2023-02-31T00:00Z", "2026-12-09 10:00", "+002026-01-01T00:00:00Z"], ["soon", "", "2026-12-09T24:00:01Z", "2026-02-32"]), ...(chance(0.4) ? { done: good([true, false], ["y"]) } : {}) })));
  return state;
}

function blockFor(spec: any): any {
  const block: any = { version: good([1], [2, "1"]), blockId: good(["b1", "blk-2", "1"], ["_b", "", "botId"]), spec, state: stateFor(spec) };
  if (chance(0.3)) {
    block.vault = { kind: good(["login", "card", "contact"], ["note"]) };
    if (chance(0.5)) {
      block.vault.saved = { id: good(["v1", "codebot:1"], [""]), name: good(["Visa", ""], ["n".repeat(513), 5]) };
      set(block.vault.saved, "brand", maybe(0.5, () => good(["visa", "amex"], ["diners"])));
      set(block.vault.saved, "last4", maybe(0.5, () => good(["4242"], ["424", "abcd", 4242])));
    }
  }
  set(block, "apiKey", maybe(0.2, () => pick([true, false, "yes"])));
  set(block, "location", maybe(0.2, () => pick([true, false])));
  if (chance(noise / 5)) delete block.state;
  return block;
}

const cases: any[] = [];
const safe = (f: () => any) => {
  try {
    return { ok: clone(f()) };
  } catch (error) {
    return { threw: String((error as Error).message) };
  }
};
for (let i = 0; i < 1200; i++) {
  const raw = anySpec();
  const spec = ui.normalizeUiBlockSpec(raw);
  const entry: any = { raw: clone(raw), spec: clone(spec) };
  if (spec) {
    const answers = answersFor(spec);
    const response = responseFor(spec);
    entry.questions = clone(ui.uiBlockFallbackQuestions(spec));
    entry.answers = answers;
    entry.fromAnswers = safe(() => ui.uiBlockResponseFromAnswers(spec, answers));
    entry.previewEdit = safe(() => ui.uiConfirmPreviewEdit(spec, answers));
    entry.editable = ui.uiConfirmPreviewEditable(spec);
    entry.response = clone(response);
    const valid = ui.validateUiBlockResponse(spec, response);
    entry.valid = clone(valid);
    entry.privileged = Object.fromEntries(["go", "a", "1", "stop", "edit_preview", "nope", "_text"].map((id) => [id, ui.uiBlockActionIsPrivileged(spec, id)]));
    entry.hasPrivileged = ui.uiBlockHasPrivilegedAction(spec);
    const answered = valid ?? (entry.fromAnswers.ok as any);
    if (answered) {
      entry.answered = answered;
      entry.answersFromResponse = clone(ui.uiBlockAnswersFromResponse(spec, answered));
      entry.outcome = ui.uiBlockOutcomeText(spec, answered);
      entry.outcomeListed = ui.uiBlockOutcomeText(spec, answered, (items) => items.map((x) => `[${x}]`).join(" + "));
      const preview = pick([undefined, "Edited text", spec.preview]);
      entry.preview = preview ?? null;
      entry.withPreview = clone(ui.uiConfirmAnswersWithPreview(spec, answered, preview));
      const actionIds = (spec.actions ?? []).map((a: any) => a.id);
      entry.answeredBlock = {
        version: 1,
        blockId: "b1",
        spec,
        state: {
          status: "answered",
          response: answered,
          outcome: entry.outcome || undefined,
          ...(chance(0.5) ? { respondedBy: { id: "u1", name: "Ada" } } : {}),
          respondedAt: "2026-12-09T10:00:00.000Z",
          ...(actionIds.length && chance(0.4) ? { autoAnswer: { actionId: pick(actionIds), at: "2026-12-09T10:00:05.000Z", done: true } } : {}),
        },
        ...(spec.type === "form" && chance(0.3) ? { vault: { kind: pick(["login", "card", "contact"]), saved: { id: "v1", name: "Visa", brand: "visa", last4: "4242" } } } : {}),
        ...(chance(0.2) ? { apiKey: true } : {}),
        ...(chance(0.2) ? { location: true } : {}),
      };
      entry.answeredBlock = clone(entry.answeredBlock);
      entry.normalizedAnsweredBlock = clone(ui.normalizeConversationUiBlock(entry.answeredBlock));
    }
  }
  const block = blockFor(spec ?? raw);
  entry.block = clone(block);
  entry.normalizedBlock = clone(ui.normalizeConversationUiBlock(block));
  cases.push(entry);
}
const ids = [...IDS, 5, null, "a".repeat(64), "x/y"].map((value) => ({ value, ok: ui.isUiBlockId(value) }));
writeFileSync(join(out, "ui-blocks.json"), `${JSON.stringify({ cases, ids })}\n`);
console.log("ui-blocks:", cases.length, "cases,", cases.filter((c) => c.spec).length, "valid specs,", cases.filter((c) => c.normalizedBlock).length + cases.filter((c) => c.normalizedAnsweredBlock).length, "valid blocks");
