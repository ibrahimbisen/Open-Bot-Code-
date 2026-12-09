import {
  VELM_THEME_COLOR_NAMES,
  type VelmTheme,
  type VelmThemeColorName,
  type VelmThemeColors,
  type VelmThemeMode,
} from "./velm-embed-protocol";

const COLOR_TOKENS = {
  canvas: "--codebot-bg-canvas",
  surface: "--codebot-bg-surface",
  raised: "--codebot-bg-surface-raised",
  border: "--codebot-border-grouped",
  text: "--codebot-text-primary",
  muted: "--codebot-text-muted",
  accent: "--codebot-accent",
  accentText: "--codebot-accent-text",
  onAccent: "--codebot-text-on-accent",
  danger: "--codebot-danger",
} as const satisfies Record<VelmThemeColorName, `--codebot-${string}`>;

const FONT_TOKEN = "--codebot-font-sans";
const MAX_FONT = 300;
const HEX_COLOR = /^#(?:[0-9a-f]{6}|[0-9a-f]{8})$/u;
const UNSAFE_FONT = /[;{}<>\\]|url\s*\(|expression\s*\(/iu;
const WATCHED_ATTRIBUTES = ["data-codebot-color-scheme", "data-codebot-palette", "style", "class"];

function channelHex(value: number): string {
  return Math.round(Math.min(255, Math.max(0, value)))
    .toString(16)
    .padStart(2, "0");
}

function hexOf(red: number, green: number, blue: number, alpha: number): string | null {
  if (![red, green, blue, alpha].every(Number.isFinite)) return null;
  const opaque = `#${channelHex(red)}${channelHex(green)}${channelHex(blue)}`;
  return alpha >= 1 ? opaque : `${opaque}${channelHex(alpha * 255)}`;
}

function numbersOf(text: string): number[] {
  return text
    .split(/[\s,/]+/u)
    .filter((part) => part.length > 0)
    .map((part) => (part.endsWith("%") ? Number.parseFloat(part) / 100 : Number.parseFloat(part)));
}

function colorHex(color: string): string | null {
  const value = color.trim().toLowerCase();
  if (HEX_COLOR.test(value)) return value;
  const rgb = /^rgba?\((.+)\)$/u.exec(value);
  if (rgb?.[1]) {
    const [red, green, blue, alpha = 1] = numbersOf(rgb[1]);
    if (red !== undefined && green !== undefined && blue !== undefined) return hexOf(red, green, blue, alpha);
  }
  const srgb = /^color\(srgb\s+(.+)\)$/u.exec(value);
  if (srgb?.[1]) {
    const [red, green, blue, alpha = 1] = numbersOf(srgb[1]);
    if (red !== undefined && green !== undefined && blue !== undefined) {
      return hexOf(red * 255, green * 255, blue * 255, alpha);
    }
  }
  return null;
}

function tokenColor(value: string, probe: HTMLElement): string | null {
  const color = value.trim().toLowerCase();
  if (HEX_COLOR.test(color)) return color;
  if (color.length === 0) return null;
  probe.style.removeProperty("color");
  probe.style.color = color;
  return probe.style.color === "" ? null : colorHex(getComputedStyle(probe).color);
}

function tokenFont(value: string, probe: HTMLElement): string | null {
  probe.style.removeProperty("font-family");
  probe.style.fontFamily = value.trim();
  const font = probe.style.fontFamily;
  return font.length > 0 && font.length <= MAX_FONT && !UNSAFE_FONT.test(font) ? font : null;
}

function themeMode(root: HTMLElement): VelmThemeMode {
  return root.dataset.codebotColorScheme === "light" ? "light" : "dark";
}

export function readVelmTheme(root: HTMLElement = document.documentElement): VelmTheme {
  const tokens = getComputedStyle(root);
  const probe = document.createElement("span");
  probe.hidden = true;
  (document.body ?? root).append(probe);
  try {
    const colors: Partial<Record<VelmThemeColorName, string>> = {};
    for (const name of VELM_THEME_COLOR_NAMES) {
      const color = tokenColor(tokens.getPropertyValue(COLOR_TOKENS[name]), probe);
      if (color !== null) colors[name] = color;
    }
    return { mode: themeMode(root), colors, font: tokenFont(tokens.getPropertyValue(FONT_TOKEN), probe) };
  } finally {
    probe.remove();
  }
}

function sameColors(left: VelmThemeColors, right: VelmThemeColors): boolean {
  return VELM_THEME_COLOR_NAMES.every((name) => left[name] === right[name]);
}

function sameTheme(left: VelmTheme, right: VelmTheme): boolean {
  return left.mode === right.mode && left.font === right.font && sameColors(left.colors, right.colors);
}

export function watchVelmTheme(
  onChange: (theme: VelmTheme) => void,
  root: HTMLElement = document.documentElement,
): () => void {
  let current = readVelmTheme(root);
  const observer = new MutationObserver(() => {
    const next = readVelmTheme(root);
    if (sameTheme(current, next)) return;
    current = next;
    onChange(next);
  });
  observer.observe(root, { attributes: true, attributeFilter: WATCHED_ATTRIBUTES });
  return () => observer.disconnect();
}
