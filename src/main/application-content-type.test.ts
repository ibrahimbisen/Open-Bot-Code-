// @vitest-environment node

import { describe, expect, it } from "vitest";
import { applicationContentType } from "./application-content-type";

describe("applicationContentType", () => {
  it.each([
    ["index.html", "text/html; charset=utf-8"],
    ["assets/app.js", "text/javascript; charset=utf-8"],
    ["velm/viewer.MJS", "text/javascript; charset=utf-8"],
    ["velm/vellum_web_bg.wasm", "application/wasm"],
    ["velm/codebot-velm.json", "application/json; charset=utf-8"],
    ["assets/app.js.map", "application/json; charset=utf-8"],
    ["velm/version.txt", "text/plain; charset=utf-8"],
    ["velm/fonts/inter.woff2", "font/woff2"],
    ["velm/fonts/inter.woff", "font/woff"],
    ["velm/fonts/inter.ttf", "font/ttf"],
    ["favicon.ico", "image/x-icon"],
    ["logo.svg", "image/svg+xml"],
    ["board.bin", "application/octet-stream"],
  ])("serves %s as %s", (path, type) => {
    expect(applicationContentType(path)).toBe(type);
  });
});
