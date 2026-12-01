/**
 * Publishes the window's zoom factor as the CSS variable --window-zoom.
 * The interface size setting zooms the page, but macOS draws the window buttons at their real size,
 * so CSS that keeps clear of them divides its screen-pixel offset by this factor.
 */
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
