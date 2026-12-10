const IME_PROCESS_KEY_CODE = 229;

function normalizeImeKeydown(event: KeyboardEvent): void {
  if (event.keyCode !== IME_PROCESS_KEY_CODE || event.key === "Process") return;
  Object.defineProperty(event, "key", { value: "Process", configurable: true });
  if (!event.isComposing) Object.defineProperty(event, "isComposing", { value: true, configurable: true });
}

export function installImeKeyNormalization(target: Window = window): () => void {
  target.addEventListener("keydown", normalizeImeKeydown, true);
  return () => target.removeEventListener("keydown", normalizeImeKeydown, true);
}
