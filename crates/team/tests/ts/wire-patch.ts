// Rewrites the leaf checks of a COPY of the TypeScript codec sources so that each one keeps its parameters
// (the closure variables `minimum`, `expression`, `names`, ...). Only the shapes below are recognised; every
// other closure stays opaque and needs a hand description in wire-leaves.ts.
//   (v) => { if (<clauses joined by ||>) throw new Error(<message>); return v; }
//   (input) => { if (!isDynamicRecord(input) || Object.keys(input).some((key) => !NAMES.includes(key))) throw ...; return DECODE(input); }
const NUMBER_CLAUSE = /^(\w+) (<|>|<=|>=) (.+)$/;

function splitTop(text: string, separator: string): string[] {
  const parts: string[] = [];
  let depth = 0, last = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === "(" || c === "[" || c === "{") depth++;
    else if (c === ")" || c === "]" || c === "}") depth--;
    else if (depth === 0 && text.startsWith(separator, i)) { parts.push(text.slice(last, i)); last = i + separator.length; i += separator.length - 1; }
  }
  parts.push(text.slice(last));
  return parts.map((p) => p.trim());
}

function matchBrace(text: string, open: number): number {
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    const c = text[i];
    if (c === "{") depth++;
    else if (c === "}") { depth--; if (depth === 0) return i; }
    else if (c === '"' ) { i++; while (i < text.length && text[i] !== '"') { if (text[i] === "\\") i++; i++; } }
    else if (c === "/" && text[i + 1] === "/") { while (i < text.length && text[i] !== "\n") i++; }
  }
  return -1;
}

const strip = (e: string) => { let t = e.trim(); while (t.startsWith("(") && t.endsWith(")") && splitTop(t.slice(1, -1), ")").length === 1 && balanced(t.slice(1, -1))) t = t.slice(1, -1).trim(); return t; };
const balanced = (t: string) => { let d = 0; for (const c of t) { if (c === "(") d++; if (c === ")") d--; if (d < 0) return false; } return d === 0; };

/** Returns the spec expression (JS source) for a clause list, or null when a clause is not understood. */
function leafSpec(v: string, cond: string, message: string): string | null {
  const clauses = splitTop(cond, "||").map(strip);
  const spec: string[] = [`message: ${message}`];
  let kind: "num" | "str" | "true" | null = null;
  const esc = (s: string) => s;
  for (let clause of clauses) {
    let m: RegExpMatchArray | null;
    if (clause === `${v} !== true`) { kind = "true"; continue; }
    if ((m = clause.match(new RegExp(`^!(\\[[^\\]]*\\])\\.includes\\(${v}\\)$`)))) { spec.push(`choices: (${m[1]})`); continue; }
    if (clause === `typeof ${v} !== "number"`) { kind = "num"; continue; }
    if (clause === `typeof ${v} !== "string"` || clause === `!isString(${v})`) { kind = "str"; continue; }
    if ((m = clause.match(new RegExp(`^!Number\\.(isInteger|isSafeInteger|isFinite)\\(${v}\\)$`)))) { spec.push(`numeric: "${m[1]}"`); continue; }
    if ((m = clause.match(new RegExp(`^${v} (<|<=) (.+)$`)))) { spec.push(m[1] === "<" ? `min: (${m[2]})` : `minExclusive: (${m[2]})`); continue; }
    if ((m = clause.match(new RegExp(`^${v} > (.+)$`)))) { spec.push(`max: (${m[1]})`); continue; }
    if ((m = clause.match(new RegExp(`^Math\\.abs\\(${v}\\) > (.+)$`)))) { spec.push(`absMax: (${m[1]})`); continue; }
    if ((m = clause.match(new RegExp(`^(\\w+) && ${v} <= 0$`)))) { spec.push(`minExclusiveIf: [(${m[1]}), 0]`); continue; }
    if ((m = clause.match(new RegExp(`^!(.+)\\.test\\(${v}\\)$`)))) { spec.push(`regex: (${m[1]})`); continue; }
    if (clause === `Number.isNaN(Date.parse(${v}))` || clause === `!Number.isFinite(Date.parse(${v}))`) { spec.push("dateParse: true"); continue; }
    if (clause === `${v}.length === 0` || clause === `!${v}.length`) { spec.push("nonEmpty: true"); continue; }
    if (clause === `!${v}.trim().length`) { spec.push("nonBlank: true"); continue; }
    if ((m = clause.match(new RegExp(`^${v}\\.length > (.+)$`)))) { spec.push(`maxLength: (${m[1]})`); continue; }
    return null;
  }
  if (!kind) return null;
  void esc;
  return `{ kind: "${kind}", ${spec.join(", ")} }`;
}

export function patchSource(text: string): string {
  let out = text;
  const re = /\((\w+)(?:: unknown)?\)(?:: AdminDecoder)? => \{/g;
  const edits: { start: number; end: number; replacement: string }[] = [];
  let m: RegExpExecArray | null;
  while ((m = re.exec(text))) {
    const open = m.index + m[0].length - 1;
    const close = matchBrace(text, open);
    if (close < 0) continue;
    const v = m[1];
    const body = text.slice(open + 1, close).replace(/\/\/[^\n]*/g, "").replace(/\s+/g, " ").replace(/\( /g, "(").replace(/,? \)/g, ")").trim();
    const fn = text.slice(m.index, close + 1);
    // exact-keys wrapper
    let b = body.match(new RegExp(`^if \\(!isDynamicRecord\\(${v}\\) \\|\\| Object\\.keys\\(${v}\\)\\.some\\(\\(key\\) => !(\\w+|\\[[^\\]]*\\])\\.includes\\(key\\)\\)\\)\\s*throw new Error\\(("[^"]*"|\\w+)\\);\\s*return (\\w+)\\(${v}\\);$`));
    if (b) { edits.push({ start: m.index, end: close + 1, replacement: `__W.exact(${b[1]}, ${b[3]}, ${b[2]}, ${fn})` }); continue; }
    // exact keys around any inner decoder expression: `if (!isDynamicRecord(v) || Object.keys(v).some((key) => COND)) throw ...; return EXPR(v);`
    b = body.match(new RegExp(`^if \\(!isDynamicRecord\\(${v}\\) \\|\\| Object\\.keys\\(${v}\\)\\.some\\(\\((\\w+)\\) => (.+)\\)\\)\\s*throw new Error\\(("[^"]*")\\);\\s*return (.+)\\(${v}\\);$`));
    if (b && /^(fields|\w+)\(.*\)$|^\w+$/.test(b[4])) {
      const key = b[1];
      const names = [...b[2].matchAll(new RegExp(`${key} !== ("[^"]*")`, "g"))].map((x) => x[1]);
      const listed = b[2].match(new RegExp(`^!(\\[[^\\]]*\\])\\.includes\\(${key}\\)$`));
      const joined = b[2].split(" && ");
      if (listed) { edits.push({ start: m.index, end: close + 1, replacement: `__W.exact(${listed[1]}, (${b[4]}), ${b[3]}, ${fn})` }); continue; }
      if (names.length && names.length === joined.length) { edits.push({ start: m.index, end: close + 1, replacement: `__W.exact([${names.join(", ")}], (${b[4]}), ${b[3]}, ${fn})` }); continue; }
    }
    // a list cut to its first N items
    b = body.match(new RegExp(`^if \\(!Array\\.isArray\\(${v}\\)\\) throw new Error\\(("[^"]*")\\); return ${v}\\.slice\\(0, ([\\w_]+)\\)\\.map\\((\\w+)\\);$`));
    if (b) { edits.push({ start: m.index, end: close + 1, replacement: `__W.truncList(${b[3]}, ${b[2]}, ${b[1]}, ${fn})` }); continue; }
    // a message with text and attachment drafts: not blank text without drafts (optionally behind an exact-keys guard)
    b = body.match(new RegExp(`^(?:if \\(!isDynamicRecord\\(${v}\\) \\|\\| Object\\.keys\\(${v}\\)\\.some\\(\\((\\w+)\\) => !(\\w+)\\.includes\\(\\1\\)\\)\\) throw new Error\\(("[^"]*")\\); )?const value = (\\w+)\\(${v}\\); if \\(!isDynamicRecord\\(value\\) \\|\\| typeof value\\.text !== "string" \\|\\| !Array\\.isArray\\(value\\.attachmentDraftIds\\)\\) throw new Error\\(("[^"]*")\\); if \\(!value\\.text\\.trim\\(\\) && value\\.attachmentDraftIds\\.length === 0\\) throw new Error\\(("[^"]*")\\); return value;$`));
    if (b && b[5] === b[6]) {
      const inner = `__W.blankText(${b[4]}, ${b[5]}, (${v}) => ${b[4]}(${v}))`;
      edits.push({ start: m.index, end: close + 1, replacement: b[2] ? `__W.exact(${b[2]}, ${inner}, ${b[3]}, ${fn})` : `__W.blankText(${b[4]}, ${b[5]}, ${fn})` });
      continue;
    }
    // `pattern(expression, maximum)`: text up to a length, then a regular expression
    b = body.match(new RegExp(`^const text = string\\((\\w+)\\)\\(${v}\\); if \\(typeof text !== "string" \\|\\| !(\\w+)\\.test\\(text\\)\\) throw new Error\\(("[^"]*")\\); return text;$`));
    if (b) { edits.push({ start: m.index, end: close + 1, replacement: `__W.textPattern(${b[1]}, ${b[2]}, ${b[3]}, ${fn})` }); continue; }
    // dispatch on a text field through a map of decoders
    b = body.match(new RegExp(`^const decode = isDynamicRecord\\(${v}\\) && typeof ${v}\\.(\\w+) === "string" \\? (.+)\\.get\\(${v}\\.\\1\\) : undefined;\\s*if \\(!decode\\)\\s*throw new Error\\(("[^"]*")\\);\\s*return decode\\(${v}\\);$`, "s"));
    if (b) { edits.push({ start: m.index, end: close + 1, replacement: `__W.dispatch("${b[1]}", (${b[2]}), ${b[3]}, ${fn})` }); continue; }
    b = body.match(new RegExp(`^if \\(!Array\\.isArray\\(${v}\\) \\|\\| ${v}\\.length > (\\w+)\\)\\s*throw new Error\\(("[^"]*")\\);\\s*return ${v}\\.map\\((\\w+)\\);$`));
    if (b) { edits.push({ start: m.index, end: close + 1, replacement: `__W.listMsg(${b[3]}, ${b[1]}, ${b[2]}, ${fn})` }); continue; }
    // record of decoded keys and values
    const keyValue = `\\(\\[(\\w+), (\\w+)\\]\\) => \\[(\\w+)\\((\\w+)\\), (\\w+)\\((\\w+)\\)\\]`;
    b = body.match(new RegExp(`^if \\(!isDynamicRecord\\(${v}\\) \\|\\| Object\\.keys\\(${v}\\)\\.length > (\\w+)\\)\\s*throw new Error\\(("[^"]*")\\);\\s*return Object\\.fromEntries\\(Object\\.entries\\(${v}\\)\\.map\\(${keyValue}\\)\\);$`, "s"));
    if (b && b[6] === b[3] && b[8] === b[4]) { edits.push({ start: m.index, end: close + 1, replacement: `__W.recordOf(${b[5]}, ${b[7]}, ${b[1]}, ${b[2]}, ${b[2]}, ${fn})` }); continue; }
    b = body.match(new RegExp(`^if \\(!isDynamicRecord\\(${v}\\)\\)\\s*throw new Error\\(("[^"]*")\\);\\s*const entries = Object\\.entries\\(${v}\\);\\s*if \\(entries\\.length > (\\w+)\\)\\s*throw new Error\\(("[^"]*")\\);\\s*return Object\\.fromEntries\\(entries\\.map\\(${keyValue}\\)\\);$`, "s"));
    if (b && b[7] === b[4] && b[9] === b[5]) { edits.push({ start: m.index, end: close + 1, replacement: `__W.recordOf(${b[6]}, ${b[8]}, ${b[2]}, ${b[1]}, ${b[3]}, ${fn})` }); continue; }
    b = body.match(new RegExp(`^const decoded = list\\((\\w+), (\\w+)\\)\\(${v}\\); if \\(!Array\\.isArray\\(decoded\\) \\|\\| decoded\\.length === 0\\) throw new Error\\(("[^"]*")\\); return decoded;$`));
    if (b) { edits.push({ start: m.index, end: close + 1, replacement: `__W.nonEmptyList(${b[1]}, ${b[2]}, ${b[3]}, ${fn})` }); continue; }
    b = body.match(new RegExp(`^const decoded = string\\((\\w+)\\)\\(${v}\\); if \\(!isString\\(decoded\\) \\|\\| decoded\\.length === 0\\) throw new Error\\(("[^"]*")\\); return decoded;$`));
    if (b) { edits.push({ start: m.index, end: close + 1, replacement: `__W.nonEmptyText(${b[1]}, ${b[2]}, ${fn})` }); continue; }
    b = body.match(new RegExp(`^if \\(isDynamicRecord\\(${v}\\) && ${v}\\.ok === true\\) return (.+)\\(${v}\\); if \\(isDynamicRecord\\(${v}\\) && ${v}\\.ok === false\\) return (.+)\\(${v}\\); throw new Error\\(("[^"]*")\\);$`));
    if (b) { edits.push({ start: m.index, end: close + 1, replacement: `__W.okSwitch((${b[1]}), (${b[2]}), ${b[3]}, ${fn})` }); continue; }
    b = body.match(new RegExp(`^if \\((.+)\\) \\{? ?throw new Error\\(("[^"]*"|\\w+)\\);? ?\\}? ?return ${v};$`, "s"));
    if (b) {
      const spec = leafSpec(v, b[1].replace(/\s+/g, " "), b[2]);
      if (spec) edits.push({ start: m.index, end: close + 1, replacement: `__W.leaf(${spec}, ${fn})` });
    }
  }
  // `(v) => isDynamicRecord(v) && v.kind === "once" ? A(v) : B(v)`
  const kindRe = /\((\w+)\)(?:: AdminDecoder)? =>\s*isDynamicRecord\(\1\) && \1\.kind === "once"\s*\?\s*(\w+)\(\1\)\s*:\s*(\w+)\(\1\)/g;
  while ((m = kindRe.exec(text))) edits.push({ start: m.index, end: m.index + m[0].length, replacement: `__W.kindSwitch("once", ${m[2]}, ${m[3]}, ${m[0]})` });
  for (const e of edits.sort((a, b2) => b2.start - a.start)) out = out.slice(0, e.start) + e.replacement + out.slice(e.end);
  if (edits.length) out = `import * as __W from "./admin-wire";\n` + out;
  return out;
}
