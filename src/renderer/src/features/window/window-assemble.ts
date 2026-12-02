import { prefersReducedMotion } from "@codebot/ui/utils";

const ASSEMBLE_ATTRIBUTE = "data-codebot-window-assemble";
const PIECE_ATTRIBUTE = "data-window-assemble";
const DELAY_PROPERTY = "--window-assemble-delay";
const ASSEMBLE_MS = 2600;
const MAX_STAGGER = 10;

const PIECES = [
  {
    motion: "left",
    selector: ".window-rail-logo, .window-rail-group > *, .window-rail-server-slot",
    at: 250,
    step: 50,
  },
  {
    motion: "up",
    selector: ".sidebar-search-wrap, .sidebar-compact-search, .sidebar-section-toggle, .agent-row",
    at: 350,
    step: 60,
  },
  { motion: "up", selector: ".sidebar-topbar > *, .conversation-header", at: 550, step: 70 },
  { motion: "up", selector: ".virtual-chat-row > *, .composer-wrap", at: 650, step: 120 },
] as const;

let decided = false;

function onScreen(element: Element): boolean {
  const box = element.getBoundingClientRect();
  return (
    box.width > 0 &&
    box.height > 0 &&
    box.bottom > 0 &&
    box.right > 0 &&
    box.top < window.innerHeight &&
    box.left < window.innerWidth
  );
}

function markPieces(appWindow: Element, startedAt: number): void {
  const elapsed = performance.now() - startedAt;
  for (const piece of PIECES) {
    const shown = [...appWindow.querySelectorAll<HTMLElement>(piece.selector)].filter(onScreen);
    shown.forEach((element, index) => {
      if (element.hasAttribute(PIECE_ATTRIBUTE) || getComputedStyle(element).animationName !== "none") return;
      const delay = piece.at + Math.min(index, MAX_STAGGER) * piece.step - elapsed;
      element.style.setProperty(DELAY_PROPERTY, `${Math.round(delay)}ms`);
      element.setAttribute(PIECE_ATTRIBUTE, piece.motion);
    });
  }
}

export function assembleWindowOnce(wanted: boolean): void {
  if (decided) return;
  decided = true;
  const appWindow = document.querySelector(".app-window");
  if (!wanted || !appWindow || document.hidden || prefersReducedMotion()) return;
  const root = document.documentElement;
  const startedAt = performance.now();
  root.setAttribute(ASSEMBLE_ATTRIBUTE, "");
  markPieces(appWindow, startedAt);
  let frame = 0;
  const mounts = new MutationObserver(() => {
    frame ||= requestAnimationFrame(() => {
      frame = 0;
      markPieces(appWindow, startedAt);
    });
  });
  mounts.observe(appWindow, { childList: true, subtree: true });
  setTimeout(() => {
    mounts.disconnect();
    cancelAnimationFrame(frame);
    root.removeAttribute(ASSEMBLE_ATTRIBUTE);
    for (const element of appWindow.querySelectorAll<HTMLElement>(`[${PIECE_ATTRIBUTE}]`)) {
      element.removeAttribute(PIECE_ATTRIBUTE);
      element.style.removeProperty(DELAY_PROPERTY);
    }
  }, ASSEMBLE_MS);
}
