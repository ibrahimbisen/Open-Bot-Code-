export function syncWindowZoom(): void {
  const root = document.documentElement;
  const update = () => {
    const ratio = window.innerWidth > 0 ? window.outerWidth / window.innerWidth : 1;
    const zoom = Number.isFinite(ratio) && ratio >= 0.5 && ratio <= 2 ? ratio : 1;
    root.style.setProperty("--window-zoom", zoom.toFixed(3));
  };
  update();
  window.addEventListener("resize", update);
}
