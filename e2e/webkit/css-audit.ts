import { readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { parseArgs } from "node:util";
import postcss, { type AtRule, type ChildNode, type Container, type Declaration, type Rule } from "postcss";
import { REPO } from "../harness/paths";

export type CssItemKind = "declaration" | "selector" | "media" | "supports" | "at-rule";

export interface CssItem {
  id: number;
  kind: CssItemKind;
  text: string;
  property?: string;
  value?: string;
  rule?: number;
  where: string[];
}

export interface CssItemResult {
  id: number;
  ok: boolean;
}

const BUILD_TIME_AT_RULES = new Set([
  "import",
  "apply",
  "theme",
  "utility",
  "custom-variant",
  "variant",
  "source",
  "plugin",
  "config",
  "reference",
  "tailwind",
  "charset",
  "namespace",
]);

const COLLECTED_AT_RULES = new Set(["container", "property", "layer", "starting-style", "scope", "font-face", "view-transition", "counter-style", "font-feature-values", "page", "position-try"]);

class Collector {
  readonly items: CssItem[] = [];
  readonly #byKey = new Map<string, CssItem>();
  #rules = 0;

  add(kind: CssItemKind, text: string, where: string, extra: Partial<CssItem> = {}): CssItem {
    const key = `${kind}\u0000${text}`;
    const known = this.#byKey.get(key);
    if (known) {
      if (known.where.length < 12 && !known.where.includes(where)) known.where.push(where);
      return known;
    }
    const item: CssItem = { id: this.items.length, kind, text, where: [where], ...extra };
    this.items.push(item);
    this.#byKey.set(key, item);
    return item;
  }

  nextRule(): number {
    this.#rules += 1;
    return this.#rules;
  }
}

function insideKeyframes(node: ChildNode): boolean {
  let parent: Container | undefined = node.parent as Container | undefined;
  while (parent && parent.type !== "root") {
    if (parent.type === "atrule" && /keyframes$/u.test((parent as AtRule).name)) return true;
    parent = parent.parent as Container | undefined;
  }
  return false;
}

function insideBuildTimeAtRule(node: ChildNode): boolean {
  let parent: Container | undefined = node.parent as Container | undefined;
  while (parent && parent.type !== "root") {
    if (parent.type === "atrule" && BUILD_TIME_AT_RULES.has((parent as AtRule).name)) return true;
    parent = parent.parent as Container | undefined;
  }
  return false;
}

function hasNestedSelectorParent(rule: Rule): boolean {
  let parent: Container | undefined = rule.parent as Container | undefined;
  while (parent && parent.type !== "root") {
    if (parent.type === "rule") return true;
    parent = parent.parent as Container | undefined;
  }
  return false;
}

export function collectCss(files: string[], base: string): CssItem[] {
  const collector = new Collector();
  for (const file of files) {
    const text = readFileSync(file, "utf8");
    let root: postcss.Root;
    try {
      root = postcss.parse(text, { from: file });
    } catch (error) {
      process.stderr.write(`skip ${file}: ${String(error)}\n`);
      continue;
    }
    const at = (node: ChildNode) => `${relative(base, file)}:${node.source?.start?.line ?? 0}`;
    const ruleIds = new Map<Rule, number>();
    root.walk((node) => {
      if (insideBuildTimeAtRule(node)) return;
      if (node.type === "atrule") {
        const atRule = node as AtRule;
        const name = atRule.name.toLowerCase();
        if (BUILD_TIME_AT_RULES.has(name) || /keyframes$/u.test(name)) return;
        if (name === "media") collector.add("media", atRule.params.trim(), at(node));
        else if (name === "supports") collector.add("supports", atRule.params.trim(), at(node));
        else if (COLLECTED_AT_RULES.has(name)) collector.add("at-rule", `@${name} ${atRule.params.trim()}`.trim(), at(node));
        return;
      }
      if (node.type === "rule") {
        const rule = node as Rule;
        if (insideKeyframes(node)) return;
        ruleIds.set(rule, collector.nextRule());
        if (hasNestedSelectorParent(rule) && /&/u.test(rule.selector)) return;
        for (const selector of rule.selectors) {
          const trimmed = selector.trim();
          if (trimmed && !trimmed.includes("&")) collector.add("selector", trimmed, at(node));
        }
        return;
      }
      if (node.type === "decl") {
        const decl = node as Declaration;
        if (decl.prop.startsWith("--") || insideKeyframes(node)) return;
        const property = decl.prop.toLowerCase();
        const value = decl.value.trim();
        const parentRule = decl.parent?.type === "rule" ? ruleIds.get(decl.parent as Rule) : undefined;
        collector.add("declaration", `${property}: ${value}`, at(node), { property, value, rule: parentRule });
      }
    });
  }
  return collector.items;
}

export function cssFilesUnder(paths: string[]): string[] {
  const files: string[] = [];
  const visit = (path: string) => {
    const stats = statSync(path);
    if (stats.isDirectory()) {
      for (const entry of readdirSync(path)) {
        if (entry === "node_modules" || entry.startsWith(".")) continue;
        visit(join(path, entry));
      }
    } else if (path.endsWith(".css")) {
      files.push(path);
    }
  };
  for (const path of paths) visit(resolve(path));
  return files.sort();
}

export function cssSupportDriver(items: CssItem[], output: string): string {
  return `(async () => {
  const items = ${JSON.stringify(items.map(({ id, kind, text, property, value }) => ({ id, kind, text, property, value })))};
  const sheet = new CSSStyleSheet();
  const tryRule = (text) => {
    try {
      const index = sheet.insertRule(text, sheet.cssRules.length);
      const rule = sheet.cssRules[index];
      sheet.deleteRule(index);
      return Boolean(rule);
    } catch {
      return false;
    }
  };
  const results = items.map((item) => {
    let ok = false;
    try {
      if (item.kind === "declaration") {
        const value = item.value.replace(/\\s*!important\\s*$/i, "");
        ok = CSS.supports(item.property, value);
      } else if (item.kind === "selector") {
        ok = CSS.supports("selector(" + item.text + ")") || tryRule(item.text + " {}");
      } else if (item.kind === "media") {
        ok = matchMedia(item.text).media !== "not all" || item.text.trim() === "not all";
      } else if (item.kind === "supports") {
        ok = tryRule("@supports " + item.text + " {}");
      } else {
        ok = tryRule(item.text + " {}");
      }
    } catch {
      ok = false;
    }
    return { id: item.id, ok };
  });
  await window.__runner.call({ cmd: "write", name: ${JSON.stringify(output)}, text: JSON.stringify({ host: window.__runner.host, ua: navigator.userAgent, results }) });
  await window.__runner.call({ cmd: "done", code: 0 });
})();`;
}

function unprefixed(property: string): string {
  return property.replace(/^-(webkit|moz|ms|o)-/u, "");
}

export interface CssDifference {
  kind: CssItemKind;
  text: string;
  where: string[];
  coveredBy?: string;
}

export function compareCss(items: CssItem[], chromium: CssItemResult[], webkit: CssItemResult[]): CssDifference[] {
  const chromiumOk = new Map(chromium.map((result) => [result.id, result.ok]));
  const webkitOk = new Map(webkit.map((result) => [result.id, result.ok]));
  const passingByRule = new Map<number, Map<string, string>>();
  for (const item of items) {
    if (item.kind !== "declaration" || item.rule === undefined || !webkitOk.get(item.id) || !item.property) continue;
    const props = passingByRule.get(item.rule) ?? new Map<string, string>();
    props.set(unprefixed(item.property), item.text);
    passingByRule.set(item.rule, props);
  }
  const differences: CssDifference[] = [];
  for (const item of items) {
    if (webkitOk.get(item.id) !== false || chromiumOk.get(item.id) !== true) continue;
    const difference: CssDifference = { kind: item.kind, text: item.text, where: item.where };
    if (item.kind === "declaration" && item.rule !== undefined && item.property) {
      const covered = passingByRule.get(item.rule)?.get(unprefixed(item.property));
      if (covered && covered !== item.text) difference.coveredBy = covered;
    }
    differences.push(difference);
  }
  return differences;
}

async function main(): Promise<void> {
  const { values, positionals } = parseArgs({
    allowPositionals: true,
    options: {
      out: { type: "string" },
      name: { type: "string", default: "css-support.json" },
      items: { type: "string" },
      chromium: { type: "string" },
      webkit: { type: "string" },
    },
  });
  const [command, ...paths] = positionals;
  if (command === "extract") {
    const files = cssFilesUnder(paths);
    const items = collectCss(files, REPO);
    const out = resolve(values.out ?? "css-items.json");
    writeFileSync(out, `${JSON.stringify(items)}\n`);
    writeFileSync(out.replace(/\.json$/u, ".driver.js"), cssSupportDriver(items, values.name ?? "css-support.json"));
    process.stdout.write(`${files.length} files, ${items.length} items -> ${out}\n`);
    return;
  }
  if (command === "compare") {
    const items: CssItem[] = JSON.parse(readFileSync(resolve(values.items ?? ""), "utf8"));
    const chromium = JSON.parse(readFileSync(resolve(values.chromium ?? ""), "utf8")).results as CssItemResult[];
    const webkit = JSON.parse(readFileSync(resolve(values.webkit ?? ""), "utf8")).results as CssItemResult[];
    const differences = compareCss(items, chromium, webkit);
    const out = resolve(values.out ?? "css-differences.json");
    writeFileSync(out, `${JSON.stringify(differences, null, 2)}\n`);
    const open = differences.filter((difference) => !difference.coveredBy);
    process.stdout.write(`${differences.length} items only Chromium accepts; ${open.length} not covered by a prefixed twin -> ${out}\n`);
    for (const difference of open) process.stdout.write(`  [${difference.kind}] ${difference.text}  @ ${difference.where.slice(0, 4).join(", ")}\n`);
    return;
  }
  process.stderr.write("usage: css-audit.ts extract <css files or dirs...> --out items.json | compare --items --chromium --webkit --out\n");
  process.exitCode = 2;
}

if (import.meta.url === `file://${process.argv[1]}`) await main();
