export function isWebKitEngine(userAgent: string): boolean {
  return /AppleWebKit\//u.test(userAgent) && !/(Chrome|Chromium|CriOS|Edg)\//u.test(userAgent);
}

export function markWebKitEngine(root: HTMLElement = document.documentElement, userAgent = navigator.userAgent): void {
  if (isWebKitEngine(userAgent)) root.dataset.codebotEngine = "webkit";
}
