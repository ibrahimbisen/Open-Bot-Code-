export function pickedColor(value: unknown): string | null {
  return typeof value === "string" && /^#[0-9a-f]{6}$/u.test(value) ? value : null;
}

export function installEyeDropper(target: Window = window, userAgent = navigator.userAgent): void {
  const tauri = target.__TAURI__;
  if (!tauri || "EyeDropper" in target || !/\bMacintosh\b/u.test(userAgent)) return;
  const shell = tauri;
  class ShellEyeDropper {
    async open(): Promise<{ sRGBHex: string }> {
      const color = pickedColor(await shell.core.invoke("shell_pick_color"));
      if (!color) throw new DOMException("The user canceled the selection.", "AbortError");
      return { sRGBHex: color };
    }
  }
  Object.defineProperty(target, "EyeDropper", { configurable: true, writable: true, value: ShellEyeDropper });
}
