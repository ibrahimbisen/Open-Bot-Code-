// `RegExp.escape` ships in Node 24 and current Electron; the TypeScript library files used here do not declare it yet.
interface RegExpConstructor {
  escape(string: string): string;
}
