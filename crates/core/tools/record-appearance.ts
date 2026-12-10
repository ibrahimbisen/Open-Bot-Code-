// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose files to the code under test.
// Records tests/fixtures/appearance.json: the REAL AppearanceService (src/main/appearance-service.ts) and the theme
// palette files (src/main/theme-palette-files.ts) on real folders. Each case sets up the preference file and the
// `themes` folder, runs `load`, `set` and `refreshPalettes` steps, and records after each step the preference the
// renderer gets, the events, the preference file text and every file of the `themes` folder. The Rust port
// (`crates/core/src/appearance.rs`) replays the same cases. Run from the repo root:
//   bun crates/core/tools/record-appearance.ts
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
import { AppearanceService } from "../../../src/main/appearance-service";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

type Step = { op: "load" } | { op: "set"; change: Record<string, unknown> } | { op: "refresh" } | { op: "write"; file: string; text: string } | { op: "remove"; file: string };

interface Case {
  name: string;
  supports: boolean;
  appearanceFile: string | null;
  themes: Record<string, string>;
  folders?: string[];
  steps: Step[];
}

const palette = (name: string, appearance: string, colors: Record<string, string> = {}) =>
  JSON.stringify({
    name,
    appearance,
    colors: {
      canvas: "#101010",
      frame: "#202020",
      sidebar: "#303030",
      surface: "#404040",
      text: "#fafafa",
      textMuted: "#a0a0a0",
      border: "#505050",
      accent: "#3366ff",
      accentForeground: "#ffffff",
      success: "#00aa00",
      warning: "#ffaa00",
      danger: "#ff0000",
      ...colors,
    },
  });

const many: Record<string, string> = {};
for (let i = 0; i < 30; i += 1) many[`p${String(i).padStart(2, "0")}.json`] = palette(`P ${i}`, "dark");

const cases: Case[] = [
  { name: "fresh folder", supports: true, appearanceFile: null, themes: {}, steps: [{ op: "load" }] },
  { name: "fresh folder without glass", supports: false, appearanceFile: null, themes: {}, steps: [{ op: "load" }, { op: "set", change: { transparentWindow: true } }] },
  { name: "light chosen", supports: true, appearanceFile: '{"version":1,"appearance":"light"}', themes: {}, steps: [{ op: "load" }] },
  {
    name: "every field",
    supports: true,
    appearanceFile: JSON.stringify({ version: 1, appearance: "system", transparentWindow: true, palette: "codebot-light", chatBackgroundLight: "#aabbcc", chatBackgroundDark: "#112233", interfaceFont: "Inter", codeFont: "JetBrains Mono", agentRowSize: "small", themeChosen: true }),
    themes: {},
    steps: [{ op: "load" }],
  },
  {
    name: "bad fields fall back one by one",
    supports: true,
    appearanceFile: JSON.stringify({ version: 1, appearance: "dark", transparentWindow: "yes", palette: "Bad Id", chatBackgroundLight: "#AABBCC", chatBackgroundDark: "nope", interfaceFont: " Inter", codeFont: 'Bad"Font', agentRowSize: "huge", themeChosen: "no" }),
    themes: {},
    steps: [{ op: "load" }],
  },
  { name: "theme not chosen shows the first palette", supports: true, appearanceFile: '{"version":1,"appearance":"light","themeChosen":false,"palette":"gone"}', themes: {}, steps: [{ op: "load" }] },
  { name: "theme not chosen keeps a palette that exists", supports: true, appearanceFile: '{"version":1,"appearance":"light","themeChosen":false,"palette":"codebot-light"}', themes: {}, steps: [{ op: "load" }] },
  { name: "a chosen palette that is gone is null", supports: true, appearanceFile: '{"version":1,"appearance":"dark","palette":"gone"}', themes: {}, steps: [{ op: "load" }] },
  { name: "version 2", supports: true, appearanceFile: '{"version":2,"appearance":"light"}', themes: {}, steps: [{ op: "load" }] },
  { name: "bad appearance", supports: true, appearanceFile: '{"version":1,"appearance":"blue"}', themes: {}, steps: [{ op: "load" }] },
  { name: "not json", supports: true, appearanceFile: "{nope", themes: {}, steps: [{ op: "load" }] },
  { name: "empty file", supports: true, appearanceFile: "", themes: {}, steps: [{ op: "load" }] },
  { name: "array", supports: true, appearanceFile: "[]", themes: {}, steps: [{ op: "load" }] },
  {
    name: "sets",
    supports: true,
    appearanceFile: null,
    themes: {},
    steps: [
      { op: "load" },
      { op: "set", change: { interfaceFont: "Inter" } },
      { op: "set", change: { appearance: "light" } },
      { op: "set", change: { palette: null, chatBackgroundDark: "#123456" } },
      { op: "set", change: { palette: "codebot-dark-blue", agentRowSize: "large", codeFont: null } },
    ],
  },
  {
    name: "custom palette files",
    supports: true,
    appearanceFile: '{"version":1,"appearance":"dark","palette":"mine"}',
    themes: {
      "mine.json": palette("Mine", "dark", { accent: "#ABCDEF", canvas: "#11223344" }),
      "extra-keys.json": JSON.stringify({ ...JSON.parse(palette("Extra", "light")), more: 1, colors: { ...JSON.parse(palette("Extra", "light")).colors, glow: "#000000" } }),
      "short-color.json": palette("Short", "dark", { text: "#123" }),
      "system.json": palette("System", "system"),
      "spaced.json": palette(" Spaced", "dark"),
      "control.json": palette("Bell\u0007", "dark"),
      "long.json": palette("x".repeat(65), "dark"),
      "long-ok.json": palette("y".repeat(64), "dark"),
      "emoji.json": palette("😀".repeat(32), "dark"),
      "emoji-long.json": palette("😀".repeat(33), "dark"),
      "empty-name.json": palette("", "dark"),
      "missing-color.json": JSON.stringify({ name: "Missing", appearance: "dark", colors: { canvas: "#000000" } }),
      "not-json.json": "{",
      "Upper.json": palette("Upper", "dark"),
      "-dash.json": palette("Dash", "dark"),
      "note.txt": "text",
      "mine.json.bak": palette("Bak", "dark"),
      "big.json": `${palette("Big", "dark")}${" ".repeat(64 * 1024)}`,
      "dup.json": '{"name":"First","name":"Second","appearance":"dark","colors":' + JSON.stringify(JSON.parse(palette("x", "dark")).colors) + "}",
      [`${"a".repeat(64)}.json`]: palette("Sixty four", "light"),
      [`${"b".repeat(65)}.json`]: palette("Sixty five", "light"),
    },
    folders: ["folder.json"],
    steps: [{ op: "load" }],
  },
  { name: "at most 32 palette files", supports: true, appearanceFile: null, themes: many, steps: [{ op: "load" }] },
  {
    name: "palette changes",
    supports: true,
    appearanceFile: '{"version":1,"appearance":"dark","palette":"mine"}',
    themes: {},
    steps: [
      { op: "load" },
      { op: "refresh" },
      { op: "write", file: "mine.json", text: palette("Mine", "dark") },
      { op: "refresh" },
      { op: "write", file: "mine.json", text: palette("Mine 2", "light") },
      { op: "refresh" },
      { op: "remove", file: "mine.json" },
      { op: "refresh" },
    ],
  },
  {
    name: "a user edit of a built-in palette stays",
    supports: true,
    appearanceFile: null,
    themes: {
      ".seeded.json": '["codebot-dark"]\n',
      "codebot-dark.json": palette("My dark", "dark"),
    },
    steps: [{ op: "load" }],
  },
  {
    name: "an old built-in text is brought up to date",
    supports: true,
    appearanceFile: null,
    themes: {
      ".seeded.json": '["codebot-dark","codebot-light"]\n',
      ".built-in.json": `${JSON.stringify({ "codebot-dark": "old dark\n", "codebot-light": "old light\n" }, null, 2)}\n`,
      "codebot-dark.json": "old dark\n",
      "codebot-light.json": "edited light\n",
    },
    steps: [{ op: "load" }],
  },
  {
    name: "a removed built-in palette is not written again",
    supports: true,
    appearanceFile: null,
    themes: {},
    steps: [{ op: "load" }, { op: "remove", file: "codebot-dark.json" }, { op: "load" }],
  },
  {
    name: "damaged markers",
    supports: true,
    appearanceFile: null,
    themes: { ".seeded.json": "{", ".built-in.json": "[1]" },
    steps: [{ op: "load" }],
  },
];

function folderFiles(dir: string): Record<string, string | null> {
  if (!existsSync(dir)) return {};
  const files: Record<string, string | null> = {};
  for (const name of readdirSync(dir).sort()) {
    const path = join(dir, name);
    files[name] = statSync(path).isFile() ? readFileSync(path, "utf8") : null;
  }
  return files;
}

const results = [];
for (const test of cases) {
  const root = mkdtempSync(join(tmpdir(), "appearance-"));
  const path = join(root, "codebot-appearance-preference-v1.json");
  const themes = join(root, "themes");
  if (test.appearanceFile !== null) writeFileSync(path, test.appearanceFile);
  if (Object.keys(test.themes).length > 0 || test.folders) {
    mkdirSync(themes, { recursive: true });
    for (const [name, text] of Object.entries(test.themes)) writeFileSync(join(themes, name), text);
    for (const name of test.folders ?? []) mkdirSync(join(themes, name));
  }
  let service = new AppearanceService({ path, paletteDirectory: themes, supportsTransparentWindow: test.supports });
  let events: unknown[] = [];
  service.subscribe((preference) => events.push(preference));
  const steps = [];
  for (const step of test.steps) {
    let result: unknown = null;
    let error: string | null = null;
    try {
      if (step.op === "load") {
        if (steps.length > 0) {
          service = new AppearanceService({ path, paletteDirectory: themes, supportsTransparentWindow: test.supports });
          events = [];
          service.subscribe((preference) => events.push(preference));
        }
        result = await Effect.runPromise(service.load());
      } else if (step.op === "set") result = await Effect.runPromise(service.set(step.change as never));
      else if (step.op === "refresh") await Effect.runPromise(service.refreshPalettes());
      else if (step.op === "write") writeFileSync(join(themes, step.file), step.text);
      else rmSync(join(themes, step.file));
    } catch (cause) {
      error = String(cause);
    }
    steps.push({
      step,
      result,
      error,
      preference: service.preference,
      events,
      appearanceFile: existsSync(path) ? readFileSync(path, "utf8") : null,
      themes: folderFiles(themes),
    });
    events = [];
  }
  results.push({ ...test, steps });
  rmSync(root, { recursive: true, force: true });
}

writeFileSync(join(out, "appearance.json"), `${JSON.stringify(results, null, 1)}\n`);
console.log(`recorded ${results.length} cases into ${join(out, "appearance.json")}`);
