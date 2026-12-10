import { afterEach, describe, expect, it, vi } from "vitest";
import { installEyeDropper, pickedColor } from "./eye-dropper";

const MAC =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";
const LINUX = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";

interface Dropper {
  open: () => Promise<{ sRGBHex: string }>;
}

function isDropperClass(value: unknown): value is new () => Dropper {
  return typeof value === "function";
}

function installShell(answer: string | null) {
  const invoke = vi.fn((_cmd: string) => Promise.resolve(answer));
  Object.assign(window, { __TAURI__: { core: { invoke }, event: { listen: vi.fn() } } });
  return invoke;
}

function installedDropper() {
  return Object.getOwnPropertyDescriptor(window, "EyeDropper")?.value;
}

function pick(): Promise<{ sRGBHex: string }> {
  const Api = installedDropper();
  if (!isDropperClass(Api)) throw new Error("no EyeDropper");
  return new Api().open();
}

describe("the eyedropper in the Tauri shell", () => {
  afterEach(() => {
    Reflect.deleteProperty(window, "__TAURI__");
    Reflect.deleteProperty(window, "EyeDropper");
  });

  it("takes only a lowercase #rrggbb colour from the shell", () => {
    expect(pickedColor("#0a1b2c")).toBe("#0a1b2c");
    for (const value of [null, "", "#0A1B2C", "#abc", "0a1b2c", "#0a1b2c ", 7, { sRGBHex: "#000000" }])
      expect(pickedColor(value)).toBeNull();
  });

  it("asks the shell for the colour and reports a cancel as an AbortError", async () => {
    const invoke = installShell("#12ab34");
    installEyeDropper(window, MAC);
    await expect(pick()).resolves.toEqual({ sRGBHex: "#12ab34" });
    expect(invoke).toHaveBeenCalledWith("shell_pick_color");
    invoke.mockResolvedValueOnce(null);
    await expect(pick()).rejects.toMatchObject({ name: "AbortError" });
  });

  it("stays away outside the shell, on other systems and where the browser has its own", () => {
    installEyeDropper(window, MAC);
    expect(installedDropper()).toBeUndefined();
    installShell("#000000");
    installEyeDropper(window, LINUX);
    expect(installedDropper()).toBeUndefined();
    const own = class {};
    Object.assign(window, { EyeDropper: own });
    installEyeDropper(window, MAC);
    expect(installedDropper()).toBe(own);
  });
});
