export const DAV_NAMESPACE = "DAV:";
export const OWNCLOUD_NAMESPACE = "http://owncloud.org/ns";

export interface DavEntry {
  href: string;
  status: number | null;
  collection: boolean;
  prop(namespace: string, name: string): string;
}

interface XmlElement {
  name: string;
  text: string;
  children: XmlElement[];
}

interface OpenElement {
  tag: string;
  element: XmlElement;
  namespaces: ReadonlyMap<string, string>;
}

const MAX_DEPTH = 32;
const NAME = /[A-Za-z_\u0080-￿][\w.\-\u0080-￿]*(?::[A-Za-z_\u0080-￿][\w.\-\u0080-￿]*)?/uy;
const SPACE = /[ \t\r\n]*/uy;
const DECLARATION = /^<\?xml[ \t\r\n][^<>]*\?>/u;
const XML_NAMESPACE = "http://www.w3.org/XML/1998/namespace";
const NAMED_ENTITIES: ReadonlyMap<string, string> = new Map([
  ["amp", "&"],
  ["lt", "<"],
  ["gt", ">"],
  ["quot", '"'],
  ["apos", "'"],
]);

function malformed(): Error {
  return new Error("The server sent malformed XML.");
}

function isXmlCharacter(code: number): boolean {
  if (code < 0x20) return code === 0x09 || code === 0x0a || code === 0x0d;
  return code <= 0xd7ff || (code >= 0xe000 && code <= 0x10ffff && code !== 0xfffe && code !== 0xffff);
}

function decodeEntity(body: string): string {
  const named = NAMED_ENTITIES.get(body);
  if (named !== undefined) return named;
  const numeric = /^#(?:x([0-9a-f]{1,6})|([0-9]{1,7}))$/iu.exec(body);
  if (!numeric) throw malformed();
  const code = numeric[1] === undefined ? Number.parseInt(numeric[2] ?? "", 10) : Number.parseInt(numeric[1], 16);
  if (!isXmlCharacter(code)) throw malformed();
  return String.fromCodePoint(code);
}

function decodeText(raw: string): string {
  let out = "";
  let at = 0;
  for (;;) {
    const start = raw.indexOf("&", at);
    if (start < 0) return out + raw.slice(at);
    const end = raw.indexOf(";", start);
    if (end < 0) throw malformed();
    out += raw.slice(at, start) + decodeEntity(raw.slice(start + 1, end));
    at = end + 1;
  }
}

function qualified(tag: string, namespaces: ReadonlyMap<string, string>): string {
  const colon = tag.indexOf(":");
  const prefix = colon < 0 ? "" : tag.slice(0, colon);
  const namespace = namespaces.get(prefix);
  if (namespace === undefined && prefix !== "") throw malformed();
  return `{${namespace ?? ""}}${tag.slice(colon + 1)}`;
}

class XmlReader {
  readonly #source: string;
  readonly #open: OpenElement[] = [];
  #at = 0;
  #root: XmlElement | null = null;

  constructor(source: string) {
    this.#source = source.replace(/^﻿/u, "");
  }

  read(): XmlElement {
    this.#at = DECLARATION.exec(this.#source)?.[0].length ?? 0;
    while (this.#at < this.#source.length) {
      const next = this.#source.indexOf("<", this.#at);
      const end = next < 0 ? this.#source.length : next;
      this.#addText(decodeText(this.#source.slice(this.#at, end)));
      this.#at = end;
      if (next >= 0) this.#readMarkup();
    }
    if (!this.#root || this.#open.length > 0) throw malformed();
    return this.#root;
  }

  #addText(text: string): void {
    if (text === "") return;
    const parent = this.#open.at(-1);
    if (parent) parent.element.text += text;
    else if (text.trim() !== "") throw malformed();
  }

  #readMarkup(): void {
    if (this.#source.startsWith("<!--", this.#at)) {
      this.#at = this.#endOf("-->", this.#at + 4);
    } else if (this.#source.startsWith("<![CDATA[", this.#at)) {
      const start = this.#at + 9;
      this.#at = this.#endOf("]]>", start);
      if (this.#open.length === 0) throw malformed();
      this.#addText(this.#source.slice(start, this.#at - 3));
    } else if (this.#source.startsWith("</", this.#at)) {
      this.#readEndTag();
    } else {
      this.#readStartTag();
    }
  }

  #endOf(marker: string, from: number): number {
    const end = this.#source.indexOf(marker, from);
    if (end < 0) throw malformed();
    return end + marker.length;
  }

  #readEndTag(): void {
    this.#at += 2;
    const tag = this.#name();
    this.#skipSpace();
    this.#expect(">");
    if (this.#open.pop()?.tag !== tag) throw malformed();
  }

  #readStartTag(): void {
    this.#at += 1;
    const tag = this.#name();
    const attributes = this.#attributes();
    const selfClosing = this.#source.startsWith("/", this.#at);
    if (selfClosing) this.#at += 1;
    this.#expect(">");
    const parent = this.#open.at(-1);
    const namespaces = new Map(parent?.namespaces ?? [["xml", XML_NAMESPACE]]);
    for (const [name, value] of attributes) {
      if (name === "xmlns") namespaces.set("", value);
      else if (name.startsWith("xmlns:")) namespaces.set(name.slice(6), value);
    }
    const element: XmlElement = { name: qualified(tag, namespaces), text: "", children: [] };
    if (parent) parent.element.children.push(element);
    else if (this.#root) throw malformed();
    else this.#root = element;
    if (selfClosing) return;
    if (this.#open.length >= MAX_DEPTH) throw malformed();
    this.#open.push({ tag, element, namespaces });
  }

  #attributes(): Map<string, string> {
    const attributes = new Map<string, string>();
    for (;;) {
      const spaced = this.#skipSpace();
      const next = this.#source[this.#at];
      if (next === ">" || next === "/") return attributes;
      if (!spaced) throw malformed();
      const name = this.#name();
      this.#skipSpace();
      this.#expect("=");
      this.#skipSpace();
      const quote = this.#source[this.#at];
      if (quote !== '"' && quote !== "'") throw malformed();
      const start = this.#at + 1;
      this.#at = this.#endOf(quote, start);
      const value = this.#source.slice(start, this.#at - 1);
      if (value.includes("<") || attributes.has(name)) throw malformed();
      attributes.set(name, decodeText(value));
    }
  }

  #name(): string {
    NAME.lastIndex = this.#at;
    const name = NAME.exec(this.#source)?.[0];
    if (name === undefined) throw malformed();
    this.#at += name.length;
    return name;
  }

  #skipSpace(): boolean {
    SPACE.lastIndex = this.#at;
    const length = SPACE.exec(this.#source)?.[0].length ?? 0;
    this.#at += length;
    return length > 0;
  }

  #expect(character: string): void {
    if (!this.#source.startsWith(character, this.#at)) throw malformed();
    this.#at += character.length;
  }
}

const dav = (name: string) => `{${DAV_NAMESPACE}}${name}`;

function childrenNamed(element: XmlElement, name: string): XmlElement[] {
  return element.children.filter((child) => child.name === dav(name));
}

function statusCode(element: XmlElement): number | null {
  const line = childrenNamed(element, "status")[0]?.text.trim();
  if (line === undefined) return null;
  const code = /^HTTP\/[0-9.]+ ([0-9]{3})(?: |$)/u.exec(line)?.[1];
  if (code === undefined) throw malformed();
  return Number(code);
}

function readEntry(response: XmlElement): DavEntry {
  const href = childrenNamed(response, "href")[0]?.text.trim();
  if (!href) throw malformed();
  const props = new Map<string, XmlElement>();
  for (const propstat of childrenNamed(response, "propstat")) {
    const status = statusCode(propstat);
    if (status === null || status < 200 || status > 299) continue;
    for (const prop of childrenNamed(propstat, "prop")) {
      for (const value of prop.children) props.set(value.name, value);
    }
  }
  const type = props.get(dav("resourcetype"));
  return {
    href,
    status: statusCode(response),
    collection: type !== undefined && childrenNamed(type, "collection").length > 0,
    prop: (namespace, name) => props.get(`{${namespace}}${name}`)?.text.trim() ?? "",
  };
}

export function parseMultistatus(bytes: Uint8Array): DavEntry[] {
  const root = new XmlReader(new TextDecoder("utf-8", { fatal: true }).decode(bytes)).read();
  if (root.name !== dav("multistatus")) throw malformed();
  return childrenNamed(root, "response").map(readEntry);
}
