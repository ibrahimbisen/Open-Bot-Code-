// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/browser-schema.json from the REAL TypeScript of the `codebot_browser` tool arguments:
//  * `repairBrowserToolInput(tool, value).value` and `parseBrowserToolCall(tool, value)` (zod 4 with
//    `z.prettifyError`) for every browser tool, on a seeded corpus: valid calls, every field set to edge and wrong
//    values, unknown and snake_case keys, wrapped calls, string and kind-less targets, refs with snapshot lines, CSS
//    selectors with `>> nth=`, objects with a `length` key (zod measures anything with a length), nested failures;
//  * `parseBrowserStep(value)` (the `run_script` steps) on the same kind of corpus.
// Long strings are written as {"$repeat":[unit,count]} in inputs and outputs (the Rust replay expands them).
// Run from the repo root:  bun crates/runtime/tools/record-browser-schema.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { repairBrowserToolInput } from "../../../src/backend/browser-tool-input";
import { BROWSER_TOOL_DEFINITIONS, parseBrowserStep, parseBrowserToolCall } from "../../../src/backend/browser-tools";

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
const r = rng(20261210);
const pick = <T>(l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;
const chance = (p: number) => r() < p;
const clone = (v: any) => (v === undefined ? undefined : JSON.parse(JSON.stringify(v)));

// ---------------------------------------------------------------- packing of long strings
function pack(v: any): any {
  if (typeof v === "string") {
    if (v.length <= 64) return v;
    for (const size of [1, 2, 3, 4]) {
      const unit = [...v].slice(0, size).join("");
      const count = [...v].length / size;
      if (Number.isInteger(count) && unit.repeat(count) === v) return { $repeat: [unit, count] };
    }
    return v;
  }
  if (Array.isArray(v)) return v.map(pack);
  if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, pack(x)]));
  return v;
}

// ---------------------------------------------------------------- value pools
const rep = (unit: string, n: number) => unit.repeat(n);
const WRONG = [null, true, false, 0, 1, -1, 2.5, "", "x", [], ["a"], {}, { a: 1 }];
const LENGTHY = [{ length: 3 }, { length: 0 }, { length: 200 }, { length: "12" }, { length: "abc" }, { length: null }, { length: [5] }, { length: {} }, { length: true }];
function strings(max: number): any[] {
  return [
    "",
    " ",
    " ",
    "﻿",
    "\n",
    "a",
    "  padded  ",
    "日本",
    rep("x", max),
    rep("x", max + 1),
    rep("😀", max),
    rep("😀", max + 1),
    rep("😀", Math.ceil(max / 2)),
  ];
}
function stringPool(max: number): any[] {
  return [...strings(max), ...WRONG, pick(LENGTHY), pick(LENGTHY), [rep("a", 3)], Array.from({ length: max + 1 }, () => 1)].filter(
    (v) => !(Array.isArray(v) && v.length > 300),
  );
}
const INTS = [0, 1, 6, 12, 13, 49, 50, -1, 1.5, 30_000, 30_001, 120_000, 1e20, -1e20, 9007199254740991, 9007199254740992, "5", null, true, [], {}];
const NUMS = [0, 0.5, -0.5, 100_000, 100_001, -100_000, -100_001, 99999.99, 1e300, "1", null, false, [], {}];
const BOOLS = [true, false, "true", 0, 1, null, [], {}];
const REFS = ["1:main:5", "12:abc:3", "0:x:0", "1:main:5 button \"Save\"", "  2:main:7  ", "1:main", "x:main:5", "1::5", "1:a b:5", "99999999999999999999:main:1"];

function targets(): any[] {
  return [
    { kind: "ref", ref: "1:main:5", revision: 1 },
    { kind: "ref", ref: "1:main:5" },
    { kind: "ref", ref: " 3:main:9 link \"Next\"" },
    { kind: "ref", ref: "1:main:5", revision: -1 },
    { kind: "ref", ref: "1:main:5", revision: 1.5 },
    { kind: "ref", ref: "", revision: 1 },
    { kind: "ref", ref: rep("r", 129), revision: 1 },
    { kind: "ref", ref: "1:main:5", revision: 1, extra: true },
    { ref: "1:main:5" },
    { ref: "4:main:2 textbox \"Email\"" },
    { kind: "role", role: "button", name: "Save" },
    { kind: "role", role: "button", name: "Save", exact: true, nth: 2 },
    { kind: "role", role: "  ", name: "Save" },
    { kind: "role", role: rep("r", 65) },
    { kind: "role", role: "button", name: { name: "Save", exact: true } },
    { kind: "role", role: "button", name: { name: "Save" } },
    { kind: "role", role: "button", name: "  " },
    { kind: "role", role: "button", nth: 49 },
    { kind: "role", role: "button", nth: 50 },
    { kind: "role", role: "button", nth: -1 },
    { kind: "role", role: "button", nth: 1.5 },
    { kind: "role", role: "button", nth: "1" },
    { kind: "role", role: "button", exact: "yes" },
    { role: "link", name: "Home" },
    { kind: "text", text: "Delete" },
    { kind: "text", text: "  Delete  ", exact: false, nth: 0 },
    { kind: "text", text: "" },
    { kind: "text", text: rep("t", 501) },
    { text: "Sign in" },
    { kind: "css", selector: "#save" },
    { kind: "css", selector: "button >> nth=2" },
    { kind: "css", selector: "  div.item  >>  nth=7 " },
    { kind: "css", selector: "a >> nth=2", nth: 1 },
    { kind: "css", selector: rep("s", 2001) },
    { kind: "css", selector: " " },
    { selector: "input[name=q]" },
    { css: "#login" },
    { css: "#login", selector: "#other" },
    { css: 5 },
    { kind: "point", x: 10, y: 20 },
    { kind: "point", x: -1, y: 20 },
    { kind: "point", x: 100_001, y: 0 },
    { kind: "point", x: "1", y: 2 },
    { x: 5, y: 6 },
    { x: 5 },
    { kind: "nope" },
    { kind: 5 },
    { kind: null },
    {},
    { foo: "bar" },
    "1:main:5",
    "7:main:12 button \"Go\"",
    "css: .a .b",
    "css .item",
    "button \"Save changes\"",
    "link \"\"",
    "#plain-selector",
    "  ",
    "",
    "text=Hello",
    "div >> nth=3",
    5,
    null,
    true,
    [],
    ["1:main:5"],
    pick(LENGTHY),
  ];
}
const target = () => pick(targets());
const goodTarget = () => pick([{ kind: "ref", ref: "1:main:5", revision: 1 }, { kind: "css", selector: "#a" }, { kind: "role", role: "button", name: "Go" }, { kind: "text", text: "Next" }, { kind: "point", x: 1, y: 2 }, "1:main:4", "#b"]);

// ---------------------------------------------------------------- per tool: a valid base and field pools
type Spec = { base: () => any; fields: Record<string, () => any[]> };
const tabIdPool = () => [...stringPool(128), "t1", "chrome:abcd1234:c1:7"];
const timeoutPool = () => [...INTS, undefined];
const snapshotPool = () => BOOLS;
const vaultTextPool = () => [...stringPool(512).filter((v) => typeof v !== "string" || v.length < 600), rep("v", 512), rep("v", 513)];
const SPECS: Record<string, Spec> = {
  open: { base: () => ({ url: "https://example.com" }), fields: { url: () => [...stringPool(8192), "example.com", "javascript:alert(1)"], browser: () => ["chrome", "firefox", "", null, 1], tabId: () => ["t1", 5] } },
  list_tabs: { base: () => ({}), fields: { x: () => [1, "a"] } },
  status: { base: () => ({}), fields: { tabId: () => ["t1"] } },
  snapshot: { base: () => ({ tabId: "t1" }), fields: { tabId: tabIdPool, image: () => ["auto", "always", "never", "sometimes", "", null, true] } },
  submit_secret: {
    base: () => ({ tabId: "t1", method: "password", targets: [{ kind: "ref", ref: "1:main:5", revision: 1 }], submission: "click", submitTarget: { kind: "ref", ref: "1:main:6", revision: 1 } }),
    fields: {
      tabId: tabIdPool,
      method: () => ["password", "otp", "authenticator", "sms", "", null, 1],
      targets: () => [[], [goodTarget()], Array.from({ length: 12 }, goodTarget), Array.from({ length: 13 }, goodTarget), [target(), target()], "1:main:5", null, {}, [{ kind: "role", role: "x", nth: 1.5 }, ...Array.from({ length: 12 }, goodTarget)], [5]],
      digits: () => [0, 4, 6, 12, 13, -1, 4.5, "6", null, undefined],
      submission: () => ["click", "enter", "on_input", "auto", "", null],
      submitTarget: () => [target(), target(), undefined],
      loginId: () => [...stringPool(520), "login-1", undefined],
      username: () => vaultTextPool(),
    },
  },
  list_logins: { base: () => ({ tabId: "t1" }), fields: { tabId: tabIdPool, tab_id: () => ["t1"] } },
  list_vault_items: { base: () => ({}), fields: { kind: () => ["login"] } },
  save_vault_item: {
    base: () => ({ kind: "login", website: "https://example.com", username: "me", password: "pw" }),
    fields: {
      kind: () => ["contact", "login", "card", "note", "", null],
      id: () => [...stringPool(128).slice(0, 12), "item-1", undefined],
      label: vaultTextPool,
      fullName: vaultTextPool,
      address: () => ["1 Main St", rep("a", 513), 5],
      address2: () => ["Apt 2", null],
      city: () => ["Paris", 1],
      region: () => ["IDF", []],
      postalCode: () => ["75001", rep("1", 513)],
      country: () => ["US", "de", "", "USA", "U", "1A", " US", 5, null, rep("U", 513)],
      phone: () => ["+1 555", {}],
      email: () => ["a@b.c", true],
      website: vaultTextPool,
      username: vaultTextPool,
      password: () => ["pw", "", rep("p", 1024), rep("p", 1025), 5, null],
      twoStepKey: () => ["JBSWY3DPEHPK3PXP", "", rep("k", 1024), rep("k", 1025), 5],
      nameOnCard: () => ["A B", 3],
      expMonth: () => [1, 12, 0, 13, 6.5, "6", null],
      expYear: () => [2000, 2099, 1999, 2100, 2030.5, "2030"],
      billingContactId: () => ["c1", null, "", rep("c", 129), 5, undefined],
    },
  },
  request_vault_item: {
    base: () => ({ kind: "card", title: "Card for the flight" }),
    fields: {
      kind: () => ["login", "card", "contact", "note", null],
      title: () => [...stringPool(200)],
      label: vaultTextPool,
      fullName: () => ["Ann", 1],
      country: () => ["FR", "fra", ""],
      website: () => ["example.com", 5],
      username: () => ["me", null],
      nameOnCard: () => ["Ann", rep("n", 513)],
      expMonth: () => [5, 0, 13],
      expYear: () => [2030, 1999],
      password: () => ["x"],
    },
  },
  delete_vault_item: { base: () => ({ id: "item-1" }), fields: { id: () => stringPool(128) } },
  fill_card: {
    base: () => ({ tabId: "t1", cardId: "card-1", targets: { number: { kind: "ref", ref: "1:main:5", revision: 1 } } }),
    fields: {
      tabId: tabIdPool,
      cardId: () => stringPool(128),
      targets: () => [
        { number: goodTarget(), securityCode: goodTarget() },
        { number: goodTarget(), expiry: goodTarget(), expMonth: goodTarget() },
        { number: goodTarget(), expiry: goodTarget(), expYear: goodTarget() },
        { number: goodTarget(), expMonth: goodTarget(), expYear: goodTarget(), nameOnCard: goodTarget() },
        { number: goodTarget(), expiry: goodTarget() },
        { number: target(), expiry: target(), expMonth: target() },
        { number: goodTarget(), expiry: { kind: "css", selector: rep("s", 2001) }, expMonth: goodTarget() },
        { number: goodTarget(), expiry: { kind: "role", role: "x", nth: 1.5 }, expMonth: goodTarget() },
        { number: goodTarget(), cvc: goodTarget() },
        { expiry: goodTarget() },
        {},
        "1:main:5",
        null,
        [goodTarget()],
      ],
      timeoutMs: timeoutPool,
    },
  },
  request_takeover: { base: () => ({ tabId: "t1" }), fields: { tabId: tabIdPool, reason: () => ["sign-in-blocked", "captcha", "", null, undefined] } },
  navigate: {
    base: () => ({ tabId: "t1", url: "https://example.com" }),
    fields: { tabId: tabIdPool, url: () => [...stringPool(8192), undefined], direction: () => ["back", "forward", "reload", "up", null, undefined], timeoutMs: timeoutPool },
  },
  click: {
    base: () => ({ tabId: "t1", target: { kind: "ref", ref: "1:main:5", revision: 1 } }),
    fields: {
      tabId: tabIdPool,
      target: () => [...targets(), undefined],
      ref: () => ["1:main:5", "2:main:3 button \"x\"", 5],
      timeoutMs: timeoutPool,
      button: () => ["left", "middle", "right", "back", null],
      clickCount: () => [1, 2, 3, 0, 1.5, "1"],
      modifiers: () => [["Shift"], [], ["Alt", "Control", "Meta", "Shift"], ["Alt", "Control", "Meta", "Shift", "Alt"], ["Ctrl"], "Shift", null],
      snapshot: snapshotPool,
    },
  },
  type: {
    base: () => ({ tabId: "t1", target: { kind: "css", selector: "#q" }, text: "hello" }),
    fields: {
      tabId: tabIdPool,
      target: () => [...targets().slice(0, 30), undefined],
      text: () => ["", "hi", rep("x", 50_000), rep("x", 50_001), 5, null],
      mode: () => ["replace", "append", "insert", null, undefined],
      replace: () => [true, false, "yes"],
      clear: () => [true, false, 1],
      submit: () => BOOLS,
      timeoutMs: timeoutPool,
      snapshot: snapshotPool,
      ref: () => ["1:main:5"],
    },
  },
  fill_fields: {
    base: () => ({ tabId: "t1", revision: 1, fields: [{ ref: "1:main:5", text: "a" }] }),
    fields: {
      tabId: tabIdPool,
      revision: () => [0, 1, -1, 1.5, "1", null, undefined, 1e20],
      fields: () => [
        [],
        [{ ref: "1:main:5", value: "via value" }],
        [{ ref: "1:main:5", text: "a" }, { ref: "1:main:5", text: "b" }],
        [{ ref: "1:main:5", text: rep("a", 16_384) }],
        [{ ref: "1:main:5", text: rep("a", 8_192) }, { ref: "1:main:6", text: rep("b", 8_193) }],
        [{ ref: "1:main:5", text: rep("a", 16_385) }],
        [{ ref: "1:main:5", text: rep("é", 8_193) }],
        Array.from({ length: 16 }, (_, i) => ({ ref: `1:main:${i}`, text: "x" })),
        Array.from({ length: 17 }, (_, i) => ({ ref: `1:main:${i}`, text: "x" })),
        [{ ref: "1:main:5", text: "a", extra: 1 }],
        [{ ref: "", text: "a" }, { ref: "", text: "b" }],
        [{ ref: 5, text: "a" }, { ref: 5, text: "a" }],
        [{ ref: "2:main:5", value: "x" }, { ref: "2:main:6", value: "y" }],
        [{ ref: "2:main:5", value: "x" }, { ref: "3:main:6", value: "y" }],
        [{ ref: "2:main:5", text: "x", value: "y" }],
        [{ ref: "1:main:5" }],
        [null, "x"],
        "x",
        null,
      ],
      timeoutMs: () => [1, 30_000, 0, 30_001, 2.5, undefined],
    },
  },
  press: {
    base: () => ({ tabId: "t1", key: "Enter" }),
    fields: { tabId: tabIdPool, key: () => [...stringPool(128)], target: () => [target(), target(), target(), undefined], timeoutMs: timeoutPool, snapshot: snapshotPool, ref: () => ["1:main:5"] },
  },
  hover: { base: () => ({ tabId: "t1", target: { kind: "text", text: "Menu" } }), fields: { tabId: tabIdPool, target: () => [...targets(), undefined], timeoutMs: timeoutPool, snapshot: snapshotPool, ref: () => ["1:main:5", 7] } },
  scroll: {
    base: () => ({ tabId: "t1", deltaY: 300 }),
    fields: { tabId: tabIdPool, target: () => [target(), target(), undefined], deltaX: () => NUMS, deltaY: () => [...NUMS, undefined], timeoutMs: timeoutPool, snapshot: snapshotPool, ref: () => ["1:main:5"], delta_y: () => [5] },
  },
  select_option: {
    base: () => ({ tabId: "t1", target: { kind: "css", selector: "select" }, values: ["a"] }),
    fields: {
      tabId: tabIdPool,
      target: () => [target(), target(), target(), undefined],
      values: () => [[], ["a", "b"], [rep("v", 1000)], [rep("v", 1001)], Array.from({ length: 100 }, () => "v"), Array.from({ length: 101 }, () => "v"), "a", [5], null],
      timeoutMs: timeoutPool,
      snapshot: snapshotPool,
    },
  },
  set_checked: { base: () => ({ tabId: "t1", target: "#agree", checked: true }), fields: { tabId: tabIdPool, target: () => [target(), target(), undefined], checked: () => BOOLS, timeoutMs: timeoutPool, snapshot: snapshotPool } },
  drag: {
    base: () => ({ tabId: "t1", source: { kind: "css", selector: "#a" }, target: { kind: "css", selector: "#b" } }),
    fields: { tabId: tabIdPool, source: () => [...targets().slice(0, 40), undefined], target: () => [target(), target(), target(), undefined], timeoutMs: timeoutPool, snapshot: snapshotPool, ref: () => ["1:main:5"] },
  },
  upload_files: {
    base: () => ({ tabId: "t1", target: { kind: "css", selector: "input[type=file]" }, paths: ["/tmp/a.txt"] }),
    fields: {
      tabId: tabIdPool,
      target: () => [target(), target(), target(), undefined],
      paths: () => [[], ["a"], [""], [rep("p", 4096)], [rep("p", 4097)], Array.from({ length: 10 }, () => "f"), Array.from({ length: 11 }, () => "f"), "a", [5], null],
      timeoutMs: timeoutPool,
      snapshot: snapshotPool,
      ref: () => ["1:main:5"],
    },
  },
  wait_for: {
    base: () => ({ tabId: "t1", text: "Done" }),
    fields: {
      tabId: tabIdPool,
      target: () => [target(), target(), undefined],
      text: () => [...stringPool(2000).slice(0, 14), undefined],
      url: () => ["https://x", "", " ", undefined],
      state: () => ["load", "domcontentloaded", "dom-quiet", "networkidle", "networkidle0", "networkidle2", "idle", "quiet", "complete", "interactive", "visible", "attached", "hidden", 5, null, undefined],
      condition: () => ["text", "url", "state", "visible", "load", 5],
      snapshot: () => [true, false],
      timeoutMs: timeoutPool,
      ref: () => ["1:main:5"],
    },
  },
  evaluate: {
    base: () => ({ tabId: "t1", expression: "document.title" }),
    fields: { tabId: tabIdPool, expression: () => ["", " ", "\n\t", "1+1", rep("e", 64_000), rep("e", 64_001), 5, null], awaitPromise: () => BOOLS, timeoutMs: timeoutPool },
  },
  set_environment: {
    base: () => ({ tabId: "t1", preset: "desktop" }),
    fields: {
      tabId: tabIdPool,
      preset: () => ["fill", "desktop", "tablet", "mobile", "custom", "tv", null, undefined],
      width: () => [320, 319, 16_384, 16_385, 800.5, "800", undefined],
      height: () => [240, 239, 16_384, 16_385, 600.5, undefined],
      deviceScaleFactor: () => [0.5, 0.49, 4, 4.01, 1.5, "2", undefined],
      colorScheme: () => ["light", "dark", "system", "blue", undefined],
      reducedMotion: () => [...BOOLS, undefined],
    },
  },
  recording_start: { base: () => ({ tabId: "t1" }), fields: { tabId: tabIdPool } },
  recording_stop: { base: () => ({ tabId: "t1" }), fields: { tabId: tabIdPool } },
  act: {
    base: () => ({ tabId: "t1", revision: 1, action: { type: "click", ref: "1:main:5" } }),
    fields: {
      tabId: tabIdPool,
      revision: () => [0, 1, -1, 1.5, "1", undefined],
      action: () => [
        { type: "click", ref: "1:main:5" },
        { type: "click" },
        { type: "click", ref: "" },
        { type: "type", ref: "1:main:5", text: "hi" },
        { type: "type", ref: "1:main:5", text: "" },
        { type: "type", ref: "1:main:5", text: "  " },
        { type: "type", ref: "1:main:5" },
        { type: "key", key: "Enter" },
        { type: "key", key: rep("k", 33) },
        { type: "key" },
        { type: "scroll", deltaY: 100 },
        { type: "scroll" },
        { type: "scroll", deltaY: "100" },
        { type: "back" },
        { type: "forward", extra: true },
        { type: "reload", submit: "yes" },
        { type: "reload", key: rep("k", 129) },
        { type: "reload", text: rep("t", 50_001) },
        { type: "hover" },
        { type: 5 },
        {},
        "click",
        null,
      ],
    },
  },
  screenshot: { base: () => ({ tabId: "t1" }), fields: { tabId: tabIdPool, ref: () => [...stringPool(128).slice(0, 12), "1:main:5", undefined], save: () => [...BOOLS, undefined] } },
  run_script: {
    base: () => ({ tabId: "t1", script: "await click('#a')" }),
    fields: { tabId: tabIdPool, script: () => [...stringPool(20_000)], finalSnapshot: () => [...BOOLS, undefined], timeoutMs: () => [1_000, 999, 120_000, 120_001, 1500.5, undefined] },
  },
  handle_dialog: { base: () => ({ tabId: "t1", dialogId: "d1", accept: true }), fields: { tabId: tabIdPool, dialogId: () => stringPool(128), accept: () => BOOLS } },
  close_tab: { base: () => ({ tabId: "t1" }), fields: { tabId: tabIdPool } },
};

// ---------------------------------------------------------------- structural variants
function snakeCase(key: string): string {
  return key.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`);
}
function variants(tool: string, spec: Spec): any[] {
  const cases: any[] = [];
  const base = spec.base();
  cases.push(clone(base));
  for (const [field, pool] of Object.entries(spec.fields)) {
    for (const value of pool()) {
      const args = clone(base);
      if (value === undefined) delete args[field];
      else args[field] = clone(value);
      cases.push(args);
    }
  }
  for (let i = 0; i < 40; i++) {
    const args = clone(base);
    for (const [field, pool] of Object.entries(spec.fields)) {
      if (!chance(0.35)) continue;
      const value = pick(pool());
      if (value === undefined) delete args[field];
      else args[field] = clone(value);
    }
    if (chance(0.1)) delete args[pick(Object.keys(args).length ? Object.keys(args) : ["x"])];
    cases.push(args);
  }
  // keys the model gets wrong
  cases.push({ ...clone(base), bogus: 1 });
  cases.push({ ...clone(base), "2": "index", "10": "ten", zeta: 1, alpha: 2 });
  cases.push(Object.fromEntries(Object.entries(clone(base)).map(([k, v]) => [snakeCase(k), v])));
  cases.push({ ...Object.fromEntries(Object.entries(clone(base)).map(([k, v]) => [snakeCase(k), v])), ...clone(base) });
  cases.push({ name: tool, arguments: clone(base) });
  cases.push({ name: `codebot_browser.${tool}`, tool: "x", arguments: clone(base) });
  cases.push({ name: `other.${tool}`, arguments: clone(base) });
  cases.push({ name: tool, arguments: clone(base), extra: 1 });
  cases.push({ name: 5, arguments: clone(base) });
  cases.push({ tab_id: "t1", time_out_ms: 5, a__b: 1, _x: 2, "x_": 3, "x_Y": 4 });
  for (const v of [null, undefined, "x", 5, [], [clone(base)], true]) cases.push(v);
  return cases;
}

// ---------------------------------------------------------------- record
function run<T>(f: () => T): any {
  try {
    return { ok: clone(f()) };
  } catch (error) {
    return { throw: error instanceof Error ? error.message : String(error) };
  }
}

const calls: any[] = [];
const tools = BROWSER_TOOL_DEFINITIONS.map((d) => d.name);
for (const tool of tools) {
  const spec = SPECS[tool];
  if (!spec) throw new Error(`no spec for ${tool}`);
  for (const args of variants(tool, spec)) {
    calls.push({
      tool,
      args: pack(args === undefined ? null : args),
      undefinedArgs: args === undefined,
      repair: pack(run(() => repairBrowserToolInput(tool, args).value)),
      parse: pack(run(() => parseBrowserToolCall(tool, args))),
    });
  }
}
// Edge cases of the JS semantics: `undefined` kept as a value, `Infinity` from long digit runs, lookups that reach
// `Object.prototype`, own `__proto__` keys (only JSON.parse makes them), objects with a `length`.
const nines = "9".repeat(400);
const EDGE: Array<[string, any]> = [
  ["click", { tabId: "t1", target: { kind: "role", role: "button", name: { exact: true } } }],
  ["click", { tabId: "t1", target: { kind: "role", role: "button", name: {} } }],
  ["click", { tabId: "t1", target: { kind: "role", role: "button", name: { name: 5, exact: "x" } } }],
  ["click", { tabId: "t1", target: { kind: "role", role: "button", name: { name: " Go ", exact: false }, exact: true } }],
  ["click", { tabId: "t1", target: `${nines}:main:1` }],
  ["click", { tabId: "t1", target: { kind: "ref", ref: `${nines}:main:1` } }],
  ["click", { tabId: "t1", target: { ref: `${"1".repeat(30)}:main:1` } }],
  ["click", { tabId: "t1", target: { ref: "1:main:1", revision: null } }],
  ["click", { tabId: "t1", target: { kind: "ref", ref: " 3:main:1  button", revision: 7 } }],
  ["click", { tabId: "t1", target: "a >> nth=99999999999999999999" }],
  ["click", { tabId: "t1", target: `a >> nth=${nines}` }],
  ["click", { tabId: "t1", target: "a >> nth=007" }],
  ["click", { tabId: "t1", target: { kind: "css", selector: "a >> nth=1", nth: null } }],
  ["click", { tabId: "t1", target: { kind: "css", selector: " a\n>>\tnth=3 " } }],
  ["click", { tabId: "t1", target: { selector: null, css: "#a" } }],
  ["click", { tabId: "t1", target: { selector: 5, css: "#a" } }],
  ["click", { tabId: "t1", target: { selector: 5, role: "button" } }],
  ["click", { tabId: "t1", target: { kind: null, ref: "1:main:5" } }],
  ["click", { tabId: "t1", target: { x: 1, y: "2", text: 5 } }],
  ["click", { tabId: "t1", target: "css:  " }],
  ["click", { tabId: "t1", target: "css:\u00a0\u00a0x" }],
  ["click", { tabId: "t1", target: 'button "a\nb"' }],
  ["click", { tabId: "t1", target: 'button "a"b"' }],
  ["click", { tabId: "t1", target: "1:main:5\u00a0link" }],
  ["click", { tabId: "t1", target: "1:main:5\u2028x" }],
  ["click", { tabId: "t1", target: "\u0661:main:5" }],
  ["click", { tabId: "t1", target: { kind: "point", x: 1e-7, y: 0 } }],
  ["click", { tabId: "t1", target: { kind: "role", role: "button", nth: 1.5 }, modifiers: ["Alt", "Alt", "Alt", "Alt", "Alt"] }],
  ["click", { tabId: "t1", target: { kind: "role", role: "x", nth: 99999999999999999999 } }],
  ["wait_for", { tabId: "t1", state: "toString" }],
  ["wait_for", { tabId: "t1", state: "__proto__" }],
  ["wait_for", { tabId: "t1", state: "constructor", target: "#a" }],
  ["wait_for", { tabId: "t1", state: ["visible"], target: "#a" }],
  ["wait_for", { tabId: "t1", state: [["attached"]], target: "#a" }],
  ["wait_for", { tabId: "t1", state: ["visible"] }],
  ["wait_for", { tabId: "t1", state: "attached", target: "#a" }],
  ["wait_for", { tabId: "t1", state: "visible" }],
  ["wait_for", { tabId: "t1", state: null }],
  ["wait_for", { tabId: "t1", condition: "toString", text: "x" }],
  ["wait_for", { tabId: "t1", condition: "__proto__" }],
  ["wait_for", { tabId: "t1", condition: "text", text: "x" }],
  ["wait_for", { tabId: "t1", condition: "url" }],
  ["wait_for", { tabId: "t1", condition: null }],
  ["wait_for", { tabId: "t1", condition: "state", state: "load" }],
  ["wait_for", { tabId: "t1", snapshot: true, text: "x" }],
  ["type", { tabId: "t1", text: "x", replace: "yes", clear: true }],
  ["type", { tabId: "t1", text: "x", replace: false, clear: true }],
  ["type", { tabId: "t1", text: "x", mode: "append", replace: true }],
  ["type", { tabId: "t1", text: "x", mode: null, clear: false }],
  ["type", { tabId: "t1", text: "x", ref: "1:main:2", target: null }],
  ["fill_fields", { tabId: "t1", fields: [{ ref: `${nines}:main:1`, text: "a" }] }],
  ["fill_fields", { tabId: "t1", fields: [{ ref: "1:main:1", value: 5 }] }],
  ["fill_fields", { tabId: "t1", fields: [{ ref: "1:main:1", text: null, value: "x" }] }],
  ["fill_fields", { tabId: "t1", fields: [{ ref: " 1:main:1", text: "a" }] }],
  ["fill_fields", { tabId: "t1", fields: [{ ref: "1:main:1", text: "a" }, "x"] }],
  ["fill_fields", { tabId: "t1", revision: null, fields: [{ ref: "1:main:1", text: "a" }] }],
  ["fill_fields", { tabId: "t1", fields: [] }],
  ["fill_fields", { tabId: "t1", revision: 1, fields: [{ ref: "1:main:1", text: "a".repeat(10000) }, { ref: "1:main:2", text: "é".repeat(4000) }] }],
  ["fill_fields", { tabId: "t1", revision: 1, fields: [{ ref: "1:main:1", text: "a" }, { ref: "1:main:1", text: "b".repeat(16384) }] }],
  ["click", JSON.parse('{"tabId":"t1","target":"#a","to_string":1,"has_own_property":2,"value_of":3,"__proto__":4,"__proto_x":5,"a_b_c":6,"a_bC":7}')],
  ["click", JSON.parse('{"tabId":"t1","target":{"__proto__":{"kind":"css"},"selector":"#a"},"__proto__":{"x":1}}')],
  ["hover", JSON.parse('{"tabId":"t1","target":"#a","__proto__":null}')],
  ["snapshot", JSON.parse('{"tab_id":"t1","tabId":"t2"}')],
  ["snapshot", JSON.parse('{"tab_id":"t1","_Proto__":1,"__proto__":2}')],
  ["open", { url: "https://x", tab_id: "t1" }],
  ["open", { url: "https://x", tabId: null }],
  ["select_option", { tabId: "t1", target: "#s", values: { length: 101 } }],
  ["select_option", { tabId: "t1", target: "#s", values: "x".repeat(101) }],
  ["select_option", { tabId: "t1", target: "#s", values: Array.from({ length: 101 }, () => 5) }],
  ["upload_files", { tabId: "t1", target: "#f", paths: [1.5, "a"] }],
  ["submit_secret", { tabId: "t1", method: "otp", targets: [{ kind: "role", role: "x", nth: 1.5 }], submission: "enter" }],
  ["submit_secret", { tabId: "t1", method: "otp", targets: "1:main:5", submission: "enter" }],
  ["submit_secret", { tab_id: "t1", method: "otp", targets: [], submission: "enter" }],
  ["submit_secret", { tabId: "t1", method: "otp", targets: [{ kind: "css", selector: "#a" }], submission: "enter", digits: null }],
  ["fill_card", { tabId: "t1", cardId: "c", targets: { number: "1:main:5", expiry: { kind: "ref", ref: "1:main:6", revision: 1 }, expYear: { kind: "point", x: 1, y: 1 } } }],
  ["fill_card", { tabId: "t1", cardId: "c", targets: { number: { kind: "css", selector: "#n" }, expiry: { kind: "css", selector: "#e" }, expMonth: { kind: "css", selector: "#m" }, cvc: 1 } }],
  ["act", { tabId: "t1", revision: 1, action: { type: "click", ref: "1:main:5", extra: 1, text: 5 } }],
  ["act", { tabId: "t1", revision: 1, action: { type: "scroll", deltaY: 1e300, ref: "" } }],
  ["scroll", { tabId: "t1", deltaY: 1e300 }],
  ["set_environment", { tabId: "t1", deviceScaleFactor: 0.1 }],
  ["save_vault_item", { kind: "card", billingContactId: null, expMonth: 2, expYear: 2030 }],
  ["save_vault_item", JSON.parse('{"kind":"login","website":"x","user_name":"me"}')],
];
for (const [tool, args] of EDGE)
  calls.push({
    tool,
    args: pack(args),
    undefinedArgs: false,
    repair: pack(run(() => repairBrowserToolInput(tool, args).value)),
    parse: pack(run(() => parseBrowserToolCall(tool, args))),
  });
for (const tool of ["unknown_tool", "fill", ""]) calls.push({ tool, args: { tabId: "t1" }, undefinedArgs: false, repair: run(() => repairBrowserToolInput(tool, { tabId: "t1" }).value), parse: run(() => parseBrowserToolCall(tool, { tabId: "t1" })) });

// run_script steps: the same fields under `action`
const STEP_TOOLS: Record<string, string> = {
  navigate: "navigate",
  click: "click",
  type: "type",
  press: "press",
  hover: "hover",
  scroll: "scroll",
  select_option: "select_option",
  set_checked: "set_checked",
  wait_for: "wait_for",
  evaluate: "evaluate",
};
const steps: any[] = [];
for (const [action, tool] of Object.entries(STEP_TOOLS)) {
  const spec = SPECS[tool] as Spec;
  for (const args of variants(tool, spec).slice(0, 160)) {
    if (!args || typeof args !== "object" || Array.isArray(args)) continue;
    const { tabId: _tabId, ...rest } = args;
    const step = chance(0.1) ? { ...rest, action, tabId: "t1" } : { action, ...rest };
    steps.push({ step: pack(step), parse: pack(run(() => parseBrowserStep(step))) });
  }
}
for (const step of [JSON.parse('{"action":"click","target":"#a","__proto__":1}'), { action: "wait_for", condition: "toString", state: "idle", snapshot: false }, { action: "type", text: "x", clear: true, target: "1:main:2" }, { action: "snapshot" }, { action: "snapshot", x: 1 }, { action: "sleep", ms: 0 }, { action: "sleep", ms: 25_000 }, { action: "sleep", ms: 25_001 }, { action: "sleep", ms: 1.5 }, { action: "sleep" }, { action: "fly" }, { action: 5 }, {}, null, "click", [], { action: "click", ref: "1:main:5" }, { action: "type", ref: "2:main:3", text: "x", clear: false }, { action: "wait_for", state: "networkidle", snapshot: true }, { action: "click", target: "css: #a >> nth=1" }])
  steps.push({ step: pack(step), parse: pack(run(() => parseBrowserStep(step))) });

const file = join(out, "browser-schema.json");
writeFileSync(file, `${JSON.stringify({ calls, steps })}\n`);
console.log(`wrote ${file}: ${calls.length} calls, ${steps.length} steps`);
