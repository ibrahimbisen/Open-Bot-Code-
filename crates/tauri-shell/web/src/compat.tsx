// WKWebView compatibility probes for the Tauri shell spike. Each probe returns a short detail string or throws.
import * as Dialog from "@kobalte/core/dialog";
import * as Select from "@kobalte/core/select";
import { render } from "@solidjs/web";
import { DockviewComponent } from "dockview-core";
import "dockview-core/dist/styles/dockview.css";
import { loadMonaco } from "../../../../src/renderer/src/features/explorer/monaco-runtime";

export interface Probe {
  group: string;
  name: string;
  status: "pass" | "fail" | "warn";
  detail: string;
}

type Check = () => Promise<string | { warn: string } | undefined> | string | { warn: string } | undefined;

const css =
  (rule: string): Check =>
  () => {
    const [prop, value] = [rule.slice(0, rule.indexOf(":")), rule.slice(rule.indexOf(":") + 1)];
    if (!CSS.supports(prop.trim(), value.trim())) throw new Error("CSS.supports false");
    return "supported";
  };
const api = (name: string, test: () => boolean): [string, Check] => [
  name,
  () => {
    if (!test()) throw new Error("missing");
    return "present";
  },
];

const STATIC_CHECKS: [string, string, Check][] = [
  ...(
    [
      ["color-mix()", "color: color-mix(in oklab, red, blue)"],
      ["oklch()", "color: oklch(60% 0.2 250)"],
      ["light-dark()", "color: light-dark(white, black)"],
      [":has()", "selector(:has(a))"],
      ["backdrop-filter (-webkit-)", "-webkit-backdrop-filter: blur(4px)"],
      ["backdrop-filter (std)", "backdrop-filter: blur(4px)"],
      ["text-wrap: balance", "text-wrap: balance"],
      ["field-sizing", "field-sizing: content"],
      ["scrollbar-gutter", "scrollbar-gutter: stable"],
      ["scrollbar-width", "scrollbar-width: thin"],
      ["container-type", "container-type: inline-size"],
      ["anchor-name (anchor positioning)", "anchor-name: --a"],
      ["interpolate-size", "interpolate-size: allow-keywords"],
    ] satisfies [string, string][]
  ).map(([n, r]): [string, string, Check] => ["CSS", n, n === ":has()" ? () => selectorCheck(":has(a)") : css(r)]),
  ...(
    [
      api("structuredClone", () => typeof structuredClone === "function"),
      api("Array.prototype.toSorted", () => typeof [].toSorted === "function"),
      api("Object.groupBy", () => typeof Object.groupBy === "function"),
      api("Promise.withResolvers", () => typeof Promise.withResolvers === "function"),
      api("Set.prototype.union", () => typeof new Set().union === "function"),
      api("Intl.Segmenter", () => typeof Intl.Segmenter === "function"),
      api("requestIdleCallback", () => typeof requestIdleCallback === "function"),
      api("document.startViewTransition", () => typeof document.startViewTransition === "function"),
      api("crypto.subtle", () => typeof crypto.subtle?.digest === "function"),
      api("OffscreenCanvas", () => typeof OffscreenCanvas === "function"),
      api("CompressionStream", () => typeof CompressionStream === "function"),
      api("ResizeObserver", () => typeof ResizeObserver === "function"),
      api("CSS Custom Highlight API (CSS.highlights)", () => "highlights" in CSS),
      api("Popover API", () => "popover" in HTMLElement.prototype),
      api("RTCPeerConnection (team WebRTC)", () => typeof RTCPeerConnection === "function"),
      api("navigator.mediaDevices.getUserMedia", () => typeof navigator.mediaDevices?.getUserMedia === "function"),
      api("SpeechRecognition (webkit)", () => "webkitSpeechRecognition" in window || "SpeechRecognition" in window),
      api("Notification", () => typeof Notification === "function"),
      api("IndexedDB", () => typeof indexedDB === "object"),
      api("BroadcastChannel", () => typeof BroadcastChannel === "function"),
      api("WebGL2", () => !!document.createElement("canvas").getContext("webgl2")),
    ] satisfies [string, Check][]
  ).map(([n, c]): [string, string, Check] => ["JS API", n, c]),
  // Chromium-only APIs the renderer must not rely on.
  ...(
    [
      api("window.showOpenFilePicker (Chromium-only)", () => "showOpenFilePicker" in window),
      api("navigator.userAgentData (Chromium-only)", () => "userAgentData" in navigator),
      api("WebGPU navigator.gpu", () => "gpu" in navigator),
      api("EyeDropper (Chromium-only)", () => "EyeDropper" in window),
      api("window.chrome (Chromium-only)", () => "chrome" in window),
      api("FileSystemObserver (Chromium-only)", () => "FileSystemObserver" in window),
      api("WebCodecs VideoEncoder", () => "VideoEncoder" in window),
    ] satisfies [string, Check][]
  ).map(([n, c]): [string, string, Check] => [
    "Chromium-only",
    n,
    () => {
      try {
        return c();
      } catch {
        return { warn: "absent in WKWebView (expected); code must feature-detect" };
      }
    },
  ]),
];

function selectorCheck(sel: string): string {
  document.createDocumentFragment().querySelector(sel);
  return "supported";
}

export async function clipboardChecks(out: Probe[]): Promise<void> {
  const add = (name: string, status: Probe["status"], detail: string) =>
    out.push({ group: "Clipboard", name, status, detail });
  const ta = document.createElement("textarea");
  ta.value = "spike-clip-1";
  document.body.append(ta);
  ta.select();
  add("document.execCommand('copy')", document.execCommand("copy") ? "pass" : "fail", "legacy path");
  ta.remove();
  try {
    await navigator.clipboard.writeText("spike-clip-2");
    add("navigator.clipboard.writeText", "pass", "resolved");
  } catch (e) {
    add("navigator.clipboard.writeText", "fail", String(e));
  }
  try {
    const t = await Promise.race([
      navigator.clipboard.readText(),
      new Promise<string>((_, r) => setTimeout(() => r(new Error("timeout 3s (paste permission bubble?)")), 3000)),
    ]);
    add("navigator.clipboard.readText", t === "spike-clip-2" ? "pass" : "warn", `read back: ${t}`);
  } catch (e) {
    add("navigator.clipboard.readText", "warn", `${e} (needs user gesture in WKWebView; use Tauri clipboard plugin)`);
  }
  try {
    await navigator.clipboard.write([new ClipboardItem({ "text/plain": new Blob(["x"], { type: "text/plain" }) })]);
    add("navigator.clipboard.write(ClipboardItem)", "pass", "resolved");
  } catch (e) {
    add("navigator.clipboard.write(ClipboardItem)", "warn", String(e));
  }
}

async function monacoCheck(): Promise<string> {
  const host = document.createElement("div");
  host.style.cssText = "position:fixed;left:-9999px;width:600px;height:200px";
  document.body.append(host);
  const t0 = performance.now();
  const monaco = await loadMonaco();
  const editor = monaco.editor.create(host, { value: "const answer: number = 42;\n", language: "typescript" });
  await new Promise((r) => setTimeout(r, 400));
  const lineCount = editor.getModel()?.getLineCount();
  const tokens = host.querySelectorAll(".view-line span span").length;
  // Worker round trip: ask the TS worker for a model service.
  const worker = await monaco.typescript.getTypeScriptWorker();
  const modelUri = editor.getModel()?.uri;
  if (!modelUri) throw new Error("the Monaco editor has no model");
  const svc = await worker(modelUri);
  const syntactic = await svc.getSyntacticDiagnostics(modelUri.toString());
  editor.dispose();
  host.remove();
  return `loaded+rendered in ${Math.round(performance.now() - t0)} ms, lines=${lineCount}, token spans=${tokens}, ts worker ok (${syntactic.length} diagnostics)`;
}

function dockviewCheck(): string {
  const host = document.createElement("div");
  host.style.cssText = "position:fixed;left:-9999px;width:600px;height:300px";
  host.className = "dockview-theme-dark";
  document.body.append(host);
  const dock = new DockviewComponent(host, {
    createComponent: () => {
      const element = document.createElement("div");
      return { element, init: () => {} };
    },
  });
  dock.layout(600, 300);
  dock.addPanel({ id: "a", component: "x", title: "A" });
  dock.addPanel({ id: "b", component: "x", title: "B", position: { direction: "right" } });
  const groups = dock.groups.length;
  const tabs = host.querySelectorAll(".dv-tab").length;
  dock.dispose();
  host.remove();
  if (groups !== 2) throw new Error(`expected 2 groups, got ${groups}`);
  return `2 groups, ${tabs} tabs rendered`;
}

async function kobalteCheck(): Promise<string> {
  const host = document.createElement("div");
  document.body.append(host);
  const dispose = render(
    () => (
      <Dialog.Root open>
        <Dialog.Portal>
          <Dialog.Content data-probe="dialog">
            <Dialog.Title>Spike</Dialog.Title>
            <Select.Root
              options={["a", "b"]}
              defaultValue="a"
              itemComponent={(p) => <Select.Item item={p.item}>{p.item.rawValue}</Select.Item>}
            >
              <Select.Trigger data-probe="select">
                <Select.Value>{(s) => s.selectedOption()}</Select.Value>
              </Select.Trigger>
            </Select.Root>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>
    ),
    host,
  );
  await new Promise((r) => setTimeout(r, 300));
  const dialog = document.querySelector("[data-probe=dialog]");
  const select = document.querySelector("[data-probe=select]");
  const detail = `dialog=${!!dialog} (role=${dialog?.getAttribute("role")}), select trigger=${!!select}`;
  dispose();
  host.remove();
  if (!dialog || !select) throw new Error(detail);
  return detail;
}

async function fontsCheck(): Promise<string> {
  await document.fonts.load("14px 'Inter Variable'");
  const interOk = document.fonts.check("14px 'Inter Variable'");
  const families = [...document.fonts].map((f) => `${f.family}:${f.status}`);
  if (!interOk) throw new Error(`Inter Variable not available; faces: ${families.join(",")}`);
  return `Inter Variable ok; ${families.length} faces (${[...new Set(families)].slice(0, 4).join(", ")})`;
}

function tokensCheck(): string {
  const root = getComputedStyle(document.documentElement);
  const names = ["--codebot-bg-canvas", "--codebot-text-primary", "--codebot-accent-soft", "--codebot-border"];
  const values = names.map((n) => `${n}=${root.getPropertyValue(n).trim() || "EMPTY"}`);
  if (names.some((n) => root.getPropertyValue(n).trim() === "")) throw new Error(values.join("; "));
  return values.join("; ");
}

function dndCheck(): string {
  const a = document.createElement("div");
  const b = document.createElement("div");
  document.body.append(a, b);
  let dropped = "";
  b.addEventListener("drop", (e) => {
    dropped = e.dataTransfer?.getData("text/plain") ?? "";
  });
  const dt = new DataTransfer();
  dt.setData("text/plain", "payload");
  b.dispatchEvent(new DragEvent("drop", { dataTransfer: dt, bubbles: true }));
  a.remove();
  b.remove();
  if (dropped !== "payload") throw new Error("synthetic DragEvent+DataTransfer failed");
  return "synthetic DragEvent/DataTransfer ok (real OS drag: see report, manual)";
}

function imeCheck(): string {
  const input = document.createElement("input");
  document.body.append(input);
  const seen: string[] = [];
  for (const type of ["compositionstart", "compositionupdate", "compositionend"])
    input.addEventListener(type, () => seen.push(type));
  input.dispatchEvent(new CompositionEvent("compositionstart"));
  input.dispatchEvent(new CompositionEvent("compositionupdate", { data: "に" }));
  input.dispatchEvent(new CompositionEvent("compositionend", { data: "日" }));
  input.remove();
  const keyIsComposing = new KeyboardEvent("keydown", { isComposing: true }).isComposing;
  return `composition events dispatch ok (${seen.length}/3), KeyboardEvent.isComposing=${keyIsComposing}`;
}

function filePickerCheck(): string {
  const input = document.createElement("input");
  input.type = "file";
  input.multiple = true;
  input.setAttribute("webkitdirectory", "");
  const dirOk = "webkitdirectory" in input;
  if (!dirOk) throw new Error("webkitdirectory unsupported");
  return "<input type=file multiple webkitdirectory> supported; native picker needs tauri-plugin-dialog (no showOpenFilePicker)";
}

function storageCheck(): string {
  localStorage.setItem("spike", "1");
  const ok = localStorage.getItem("spike") === "1";
  localStorage.removeItem("spike");
  if (!ok) throw new Error("localStorage failed");
  return `localStorage ok; origin=${location.origin}; secureContext=${isSecureContext}; crossOriginIsolated=${crossOriginIsolated}`;
}

export async function runProbes(): Promise<Probe[]> {
  const out: Probe[] = [];
  const run = async (group: string, name: string, check: Check) => {
    try {
      const r = await check();
      if (r && typeof r === "object") out.push({ group, name, status: "warn", detail: r.warn });
      else out.push({ group, name, status: "pass", detail: r ?? "ok" });
    } catch (e) {
      out.push({ group, name, status: "fail", detail: e instanceof Error ? e.message : String(e) });
    }
  };
  for (const [g, n, c] of STATIC_CHECKS) await run(g, n, c);
  await run("Renderer", "CSS tokens (--codebot-*) resolve", tokensCheck);
  await run("Renderer", "Fonts (Inter Variable via @fontsource)", fontsCheck);
  await run("Renderer", "Dockview panels", dockviewCheck);
  await run("Renderer", "Kobalte Dialog+Select (Solid 2)", kobalteCheck);
  await run("Renderer", "Monaco editor + TS worker", monacoCheck);
  await run("Input", "Drag and drop (synthetic)", dndCheck);
  await run("Input", "IME composition events", imeCheck);
  await run("Input", "File picker input", filePickerCheck);
  await run("Storage", "localStorage / origin", storageCheck);
  return out;
}
