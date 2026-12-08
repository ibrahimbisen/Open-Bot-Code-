import type { WebContents } from "electron";

const expected = new WeakSet<WebContents>();

export function expectRendererExit(contents: WebContents): () => void {
  expected.add(contents);
  return () => {
    expected.delete(contents);
  };
}

export function isExpectedRendererExit(contents: WebContents): boolean {
  return expected.has(contents);
}
