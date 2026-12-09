import { afterEach, describe, expect, it, vi } from "vitest";
import { readVelmTheme, watchVelmTheme } from "./velm-theme";

const DARK_TOKENS = {
  "--codebot-bg-canvas": "#1a1a1a",
  "--codebot-bg-surface": "#212121",
  "--codebot-bg-surface-raised": "#242424",
  "--codebot-border-grouped": "#333335",
  "--codebot-text-primary": "#ffffff",
  "--codebot-text-muted": "#979797",
  "--codebot-accent": "#007cf7",
  "--codebot-accent-text": "#42a0ff",
  "--codebot-text-on-accent": "#ffffff",
  "--codebot-danger": "#fd2f3b",
  "--codebot-font-sans": "Inter, sans-serif",
};

function wearTokens(tokens: Readonly<Record<string, string>>): void {
  for (const [name, value] of Object.entries(tokens)) document.documentElement.style.setProperty(name, value);
}

afterEach(() => {
  document.documentElement.removeAttribute("style");
  delete document.documentElement.dataset.codebotColorScheme;
});

describe("the theme Velm gets from the app", () => {
  it("hands every colour token to Velm as hex, the raised surface too", () => {
    wearTokens(DARK_TOKENS);
    document.documentElement.dataset.codebotColorScheme = "dark";

    expect(readVelmTheme()).toEqual({
      mode: "dark",
      colors: {
        canvas: "#1a1a1a",
        surface: "#212121",
        raised: "#242424",
        border: "#333335",
        text: "#ffffff",
        muted: "#979797",
        accent: "#007cf7",
        accentText: "#42a0ff",
        onAccent: "#ffffff",
        danger: "#fd2f3b",
      },
      font: "Inter, sans-serif",
    });
  });

  it("turns other colour forms into hex, as a palette writes them", () => {
    wearTokens({
      ...DARK_TOKENS,
      "--codebot-bg-surface-raised": "color-mix(in srgb, #242424, #ffffff 3%)",
      "--codebot-text-muted": "rgba(20, 20, 20, 0.64)",
      "--codebot-text-primary": "#FFF",
    });

    const { colors } = readVelmTheme();

    expect(colors.raised).toBe("#2b2b2b");
    expect(colors.muted).toBe("#141414a3");
    expect(colors.text).toBe("#ffffff");
  });

  it("leaves out a colour it cannot read and a font Velm must not take", () => {
    wearTokens({
      ...DARK_TOKENS,
      "--codebot-accent": "not-a-colour",
      "--codebot-font-sans": '"Inter", url(https://fonts.example/inter.woff2)',
    });
    document.documentElement.style.removeProperty("--codebot-danger");

    const theme = readVelmTheme();

    expect(theme.colors).not.toHaveProperty("accent");
    expect(theme.colors).not.toHaveProperty("danger");
    expect(theme.colors.raised).toBe("#242424");
    expect(theme.font).toBeNull();
  });

  it("reports a change of the light and dark mode and of the raised surface", async () => {
    wearTokens(DARK_TOKENS);
    document.documentElement.dataset.codebotColorScheme = "dark";
    const changes = vi.fn();
    const stop = watchVelmTheme(changes);

    document.documentElement.dataset.codebotColorScheme = "light";
    await vi.waitFor(() => expect(changes).toHaveBeenCalledTimes(1));
    expect(changes).toHaveBeenLastCalledWith(expect.objectContaining({ mode: "light" }));

    document.documentElement.style.setProperty("--codebot-bg-surface-raised", "#fcfcfc");
    await vi.waitFor(() => expect(changes).toHaveBeenCalledTimes(2));
    expect(changes.mock.lastCall?.[0]?.colors.raised).toBe("#fcfcfc");

    stop();
    document.documentElement.dataset.codebotColorScheme = "dark";
    await Promise.resolve();
    expect(changes).toHaveBeenCalledTimes(2);
  });
});
