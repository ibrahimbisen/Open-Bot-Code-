import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { beam, sweepTheme } from "./theme-sweep";

function fakeGl() {
  return new Proxy(
    {},
    {
      get: (_target, name) => {
        if (name === "getShaderParameter" || name === "getProgramParameter") return () => true;
        if (name === "createShader" || name === "createProgram" || name === "createBuffer") return () => ({});
        return () => null;
      },
    },
  );
}

const realGetContext = Object.getOwnPropertyDescriptor(HTMLCanvasElement.prototype, "getContext");

describe("beam", () => {
  beforeEach(() => {
    Object.defineProperty(HTMLCanvasElement.prototype, "getContext", {
      configurable: true,
      value: (type: string) => (type === "webgl" ? fakeGl() : null),
    });
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: () => undefined }));
    vi.stubGlobal("requestAnimationFrame", () => 1);
    document.body.innerHTML = '<button id="target">Download</button>';
  });

  afterEach(() => {
    delete document.documentElement.dataset.codebotEngine;
    for (const node of [...document.documentElement.children])
      if (node !== document.head && node !== document.body) node.remove();
    document.body.style.removeProperty("filter");
    if (realGetContext) Object.defineProperty(HTMLCanvasElement.prototype, "getContext", realGetContext);
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("filters the whole page with the SVG ripple outside WebKit", () => {
    const target = document.getElementById("target");
    if (!target) throw new Error("no target");
    void beam(target, "in");
    expect(document.body.style.filter).toContain("theme-sweep-ring-ripple");
    expect(document.documentElement.getElementsByTagName("svg")).toHaveLength(1);
  });

  it("keeps the SVG page filter off in WebKit, where it paints on the CPU at about 13 frames a second", () => {
    document.documentElement.dataset.codebotEngine = "webkit";
    const target = document.getElementById("target");
    if (!target) throw new Error("no target");
    void beam(target, "in");
    expect(document.body.style.filter).toBe("");
    expect(document.documentElement.getElementsByTagName("svg")).toHaveLength(0);
    expect(document.documentElement.getElementsByTagName("canvas")).toHaveLength(1);
  });
});

describe("sweepTheme", () => {
  beforeEach(() => {
    Object.defineProperty(HTMLCanvasElement.prototype, "getContext", {
      configurable: true,
      value: (type: string) => (type === "webgl" ? fakeGl() : null),
    });
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: () => undefined }));
    Object.defineProperty(document, "startViewTransition", {
      configurable: true,
      value: (options: { update: () => void }) => {
        options.update();
        return {
          ready: new Promise(() => undefined),
          finished: new Promise(() => undefined),
          skipTransition: () => undefined,
        };
      },
    });
  });

  afterEach(() => {
    delete document.documentElement.dataset.codebotEngine;
    Reflect.deleteProperty(document, "startViewTransition");
    for (const node of [...document.documentElement.children])
      if (node !== document.head && node !== document.body) node.remove();
    for (const node of [...document.body.children]) node.remove();
    if (realGetContext) Object.defineProperty(HTMLCanvasElement.prototype, "getContext", realGetContext);
    vi.unstubAllGlobals();
  });

  it("gives the band canvas its own view-transition group outside WebKit", () => {
    sweepTheme(() => undefined);
    const [canvas] = document.body.getElementsByTagName("canvas");
    expect(canvas?.style.getPropertyValue("view-transition-name")).toBe("");
  });

  it("keeps the band canvas in the page in WebKit, where a named canvas group stays blank", () => {
    document.documentElement.dataset.codebotEngine = "webkit";
    sweepTheme(() => undefined);
    const [canvas] = document.body.getElementsByTagName("canvas");
    expect(canvas?.style.getPropertyValue("view-transition-name")).toBe("none");
  });
});
