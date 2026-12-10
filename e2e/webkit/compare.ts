import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import pixelmatch from "pixelmatch";
import { PNG } from "pngjs";

interface LayoutItem {
  path: string;
  depth: number;
  x: number;
  y: number;
  w: number;
  h: number;
  font: string;
  text: string;
}

interface InteractiveItem {
  tag: string;
  role: string | null;
  label: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

interface LayoutFile {
  name: string;
  interactive: InteractiveItem[];
  layout: LayoutItem[];
}

export interface ScreenComparison {
  screen: string;
  pixelsDifferent: number;
  pixelShare: number;
  sizeMismatch: string | null;
  layoutItems: { chromium: number; webkit: number };
  missingInWebkit: string[];
  missingInChromium: string[];
  moved: Array<{ path: string; text: string; chromium: string; webkit: string; delta: number }>;
  interactiveOnlyChromium: string[];
  interactiveOnlyWebkit: string[];
  relabelled: string[];
}

const GENERATED_ID = /(#|-)cl-\d+(-[a-z-]+)?/gu;
const stablePath = (path: string) => path.replace(GENERATED_ID, "");
const CLOCK_TIME = /\b\d{1,2}:\d{2}(?::\d{2})?(?:\s?[AP]M)?/gu;
const stableText = (text: string) => text.replace(CLOCK_TIME, "<time>");
const key = (item: LayoutItem) => `${item.depth}|${stablePath(item.path)}|${stableText(item.text)}`;
const VIEWPORT = { width: 1200, height: 820 };
const onScreen = (item: LayoutItem) =>
  item.x < VIEWPORT.width && item.y < VIEWPORT.height && item.x + item.w > 0 && item.y + item.h > 0;
const box = (item: { x: number; y: number; w: number; h: number }) => `${item.x},${item.y} ${item.w}x${item.h}`;

function align(chromium: LayoutItem[], webkit: LayoutItem[]) {
  const pairs: Array<[LayoutItem, LayoutItem]> = [];
  const missingInWebkit: string[] = [];
  const missingInChromium: string[] = [];
  const rest = new Map<string, LayoutItem[]>();
  for (const item of webkit) {
    const list = rest.get(key(item)) ?? [];
    list.push(item);
    rest.set(key(item), list);
  }
  for (const item of chromium) {
    const list = rest.get(key(item));
    const match = list?.shift();
    if (match) pairs.push([item, match]);
    else missingInWebkit.push(`${item.path} "${item.text}" @ ${box(item)}`);
  }
  for (const list of rest.values())
    for (const item of list) missingInChromium.push(`${item.path} "${item.text}" @ ${box(item)}`);
  return { pairs, missingInWebkit, missingInChromium };
}

function readPng(file: string): PNG | null {
  return existsSync(file) ? PNG.sync.read(readFileSync(file)) : null;
}

export function compareScreen(
  chromiumDir: string,
  webkitDir: string,
  screen: string,
  outDir: string,
  tolerance = 2,
): ScreenComparison {
  const result: ScreenComparison = {
    screen,
    pixelsDifferent: 0,
    pixelShare: 0,
    sizeMismatch: null,
    layoutItems: { chromium: 0, webkit: 0 },
    missingInWebkit: [],
    missingInChromium: [],
    moved: [],
    interactiveOnlyChromium: [],
    interactiveOnlyWebkit: [],
    relabelled: [],
  };
  const chromiumPng = readPng(join(chromiumDir, `${screen}.png`));
  const webkitPng = readPng(join(webkitDir, `${screen}.png`));
  if (chromiumPng && webkitPng) {
    if (chromiumPng.width !== webkitPng.width || chromiumPng.height !== webkitPng.height) {
      result.sizeMismatch = `${chromiumPng.width}x${chromiumPng.height} vs ${webkitPng.width}x${webkitPng.height}`;
    } else {
      const diff = new PNG({ width: chromiumPng.width, height: chromiumPng.height });
      result.pixelsDifferent = pixelmatch(
        chromiumPng.data,
        webkitPng.data,
        diff.data,
        chromiumPng.width,
        chromiumPng.height,
        {
          threshold: 0.15,
          includeAA: false,
          alpha: 0.2,
        },
      );
      result.pixelShare = Number((result.pixelsDifferent / (chromiumPng.width * chromiumPng.height)).toFixed(4));
      writeFileSync(join(outDir, `${screen}.diff.png`), PNG.sync.write(diff));
    }
  }
  const layoutFile = (dir: string): LayoutFile | null => {
    const file = join(dir, `${screen}.layout.json`);
    return existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) : null;
  };
  const chromiumLayout = layoutFile(chromiumDir);
  const webkitLayout = layoutFile(webkitDir);
  if (chromiumLayout && webkitLayout) {
    result.layoutItems = { chromium: chromiumLayout.layout.length, webkit: webkitLayout.layout.length };
    const { pairs, missingInWebkit, missingInChromium } = align(
      chromiumLayout.layout.filter(onScreen),
      webkitLayout.layout.filter(onScreen),
    );
    result.missingInWebkit = missingInWebkit.slice(0, 40);
    result.missingInChromium = missingInChromium.slice(0, 40);
    for (const [a, b] of pairs) {
      const delta = Math.max(Math.abs(a.x - b.x), Math.abs(a.y - b.y), Math.abs(a.w - b.w), Math.abs(a.h - b.h));
      if (delta > tolerance) result.moved.push({ path: a.path, text: a.text, chromium: box(a), webkit: box(b), delta });
    }
    result.moved.sort((left, right) => right.delta - left.delta);
    result.moved = result.moved.slice(0, 60);
    const name = (item: InteractiveItem) => `${item.role ?? item.tag}:${stableText(item.label)}`;
    const chromiumNames = new Set(chromiumLayout.interactive.map(name));
    const webkitNames = new Set(webkitLayout.interactive.map(name));
    const chromiumOnly = chromiumLayout.interactive.filter((item) => !webkitNames.has(name(item)));
    const webkitOnly = webkitLayout.interactive.filter((item) => !chromiumNames.has(name(item)));
    const sameControl = (a: InteractiveItem, b: InteractiveItem) =>
      a.tag === b.tag &&
      a.role === b.role &&
      Math.max(Math.abs(a.x - b.x), Math.abs(a.y - b.y), Math.abs(a.w - b.w), Math.abs(a.h - b.h)) <=
        Math.max(tolerance, 4);
    const unmatched = new Set(webkitOnly);
    for (const item of chromiumOnly) {
      const twin = [...unmatched].find((candidate) => sameControl(item, candidate));
      if (twin) {
        unmatched.delete(twin);
        result.relabelled.push(`${name(item)} -> ${twin.label}`);
      } else result.interactiveOnlyChromium.push(name(item));
    }
    result.interactiveOnlyWebkit = [...unmatched].map(name);
    result.relabelled = result.relabelled.slice(0, 40);
    result.interactiveOnlyChromium = [...new Set(result.interactiveOnlyChromium)].slice(0, 40);
    result.interactiveOnlyWebkit = [...new Set(result.interactiveOnlyWebkit)].slice(0, 40);
  }
  return result;
}

async function main(): Promise<void> {
  const { values } = parseArgs({
    options: {
      chromium: { type: "string" },
      webkit: { type: "string" },
      out: { type: "string" },
      tolerance: { type: "string", default: "2" },
    },
  });
  const chromiumDir = resolve(values.chromium ?? "");
  const webkitDir = resolve(values.webkit ?? "");
  const outDir = resolve(values.out ?? webkitDir);
  const screens = readdirSync(webkitDir)
    .filter((file) => file.endsWith(".png") && !file.endsWith(".diff.png"))
    .map((file) => file.slice(0, -4))
    .sort();
  const comparisons = screens.map((screen) =>
    compareScreen(chromiumDir, webkitDir, screen, outDir, Number(values.tolerance)),
  );
  writeFileSync(join(outDir, "comparison.json"), `${JSON.stringify(comparisons, null, 2)}\n`);
  for (const comparison of comparisons) {
    process.stdout.write(
      `${comparison.screen.padEnd(36)} pixels ${(comparison.pixelShare * 100).toFixed(2).padStart(6)}%  moved ${String(comparison.moved.length).padStart(3)}  missingInWebKit ${String(comparison.missingInWebkit.length).padStart(3)}  onlyChromium ${comparison.interactiveOnlyChromium.length}  onlyWebKit ${comparison.interactiveOnlyWebkit.length}${comparison.sizeMismatch ? `  SIZE ${comparison.sizeMismatch}` : ""}\n`,
    );
  }
}

if (import.meta.url === `file://${process.argv[1]}`) await main();
