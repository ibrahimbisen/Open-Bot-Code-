import {
  LIVE_PAGE_PREVIEW_LINE_LIMIT,
  LIVE_PAGE_PREVIEW_TEXT_LIMIT,
  type LivePagePreviewLine,
  type LivePagePreviewLineKind,
} from "@codebot/contracts/ipc";

const MAX_SOURCE_CHARS = 200_000;
const TAG_NAME = /[a-z][a-z0-9]*/iuy;
const HIDDEN = new Set(["script", "style", "template", "head", "title", "svg", "noscript"]);
const BLOCKS = new Set([
  "p",
  "div",
  "section",
  "article",
  "blockquote",
  "pre",
  "ul",
  "ol",
  "li",
  "table",
  "tr",
  "br",
  "hr",
  "body",
  "main",
  "label",
]);
const HEADING = /^h[1-6]$/u;
const ENTITY = /&(#x[0-9a-f]{1,6}|#\d{1,7}|amp|lt|gt|quot|apos|nbsp);/giu;
const NAMED: ReadonlyMap<string, string> = new Map([
  ["amp", "&"],
  ["lt", "<"],
  ["gt", ">"],
  ["quot", '"'],
  ["apos", "'"],
  ["nbsp", " "],
]);

function decodeEntity(match: string, name: string): string {
  const key = name.toLowerCase();
  const named = NAMED.get(key);
  if (named !== undefined) return named;
  const code = key.startsWith("#x") ? Number.parseInt(key.slice(2), 16) : Number.parseInt(key.slice(1), 10);
  return Number.isFinite(code) && code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : match;
}

function shorten(text: string): string {
  if (text.length <= LIVE_PAGE_PREVIEW_TEXT_LIMIT) return text;
  return `${text.slice(0, LIVE_PAGE_PREVIEW_TEXT_LIMIT - 1).replace(/[\ud800-\udbff]$/u, "")}…`;
}

function bodyOf(text: string): string {
  const open = text.search(/<body\b/iu);
  const end = open < 0 ? -1 : text.indexOf(">", open);
  const start = end < 0 ? 0 : end + 1;
  return text.slice(start, start + MAX_SOURCE_CHARS);
}

function tagEnd(source: string, from: number): number {
  let quote = "";
  for (let at = from; at < source.length; at++) {
    const character = source.charAt(at);
    if (quote !== "") {
      if (character === quote) quote = "";
    } else if (character === ">") return at + 1;
    else if (character === '"' || character === "'") quote = character;
  }
  return source.length;
}

type Token = { kind: "text"; text: string } | { kind: "open" | "close"; tag: string };

function* tokensOf(source: string): Generator<Token> {
  const lower = source.toLowerCase();
  let at = 0;
  while (at < source.length) {
    const open = source.indexOf("<", at);
    const next = open < 0 ? source.length : open;
    if (next > at) yield { kind: "text", text: source.slice(at, next) };
    if (open < 0) return;
    if (source.startsWith("<!--", open)) {
      const end = source.indexOf("-->", open + 4);
      if (end < 0) return;
      at = end + 3;
      continue;
    }
    const closing = source.charAt(open + 1) === "/";
    TAG_NAME.lastIndex = open + (closing ? 2 : 1);
    const tag = TAG_NAME.exec(source)?.[0].toLowerCase();
    if (tag === undefined) {
      yield { kind: "text", text: "<" };
      at = open + 1;
      continue;
    }
    at = tagEnd(source, TAG_NAME.lastIndex);
    if (!closing && HIDDEN.has(tag)) {
      const end = lower.indexOf(`</${tag}`, at);
      if (end < 0) return;
      at = tagEnd(source, end);
    } else yield { kind: closing ? "close" : "open", tag };
  }
}

export function liveDocExcerpt(text: string): LivePagePreviewLine[] {
  const lines: LivePagePreviewLine[] = [];
  let kind: LivePagePreviewLineKind = "text";
  let line = "";
  const endLine = () => {
    const words = line.replace(ENTITY, decodeEntity).replace(/\s+/gu, " ").trim();
    line = "";
    if (words !== "") lines.push({ kind, text: shorten(words) });
  };
  for (const token of tokensOf(bodyOf(text))) {
    if (lines.length >= LIVE_PAGE_PREVIEW_LINE_LIMIT) return lines;
    if (token.kind === "text") line += token.text;
    else if (HEADING.test(token.tag)) {
      endLine();
      kind = token.kind === "open" ? "heading" : "text";
    } else if (token.tag === "li") {
      endLine();
      kind = token.kind === "open" ? "item" : "text";
    } else if (token.tag === "td" || token.tag === "th") line += " ";
    else if (BLOCKS.has(token.tag)) endLine();
  }
  endLine();
  return lines.slice(0, LIVE_PAGE_PREVIEW_LINE_LIMIT);
}
