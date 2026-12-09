import { extname } from "node:path";

export function applicationContentType(
  path: string,
):
  | "text/html; charset=utf-8"
  | "text/javascript; charset=utf-8"
  | "text/css; charset=utf-8"
  | "application/json; charset=utf-8"
  | "text/plain; charset=utf-8"
  | "application/wasm"
  | "image/svg+xml"
  | "image/png"
  | "image/webp"
  | "image/x-icon"
  | "font/woff2"
  | "font/woff"
  | "font/ttf"
  | "application/octet-stream" {
  switch (extname(path).toLowerCase()) {
    case ".html":
      return "text/html; charset=utf-8";
    // `.mjs`: a module script needs a JavaScript type (the responses are `nosniff`).
    case ".js":
    case ".mjs":
      return "text/javascript; charset=utf-8";
    case ".css":
      return "text/css; charset=utf-8";
    // `.map`: source maps are JSON.
    case ".json":
    case ".map":
      return "application/json; charset=utf-8";
    case ".txt":
      return "text/plain; charset=utf-8";
    // WebAssembly compiles while it streams only with its own type (the Velm web bundle under /velm/).
    case ".wasm":
      return "application/wasm";
    case ".svg":
      return "image/svg+xml";
    case ".png":
      return "image/png";
    case ".webp":
      return "image/webp";
    case ".ico":
      return "image/x-icon";
    case ".woff2":
      return "font/woff2";
    case ".woff":
      return "font/woff";
    case ".ttf":
      return "font/ttf";
    default:
      return "application/octet-stream";
  }
}
