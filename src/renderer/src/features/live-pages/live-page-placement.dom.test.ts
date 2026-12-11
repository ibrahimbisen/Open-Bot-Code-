import type { LivePageBounds } from "@codebot/contracts/ipc";
import { afterEach, expect, it } from "vitest";
import { trackLivePagePlacement } from "./live-page-placement";

const PAGE = { x: 0, y: 50, width: 1000, height: 700 };

function boxAt(element: Element, box: { x: number; y: number; width: number; height: number }): void {
  element.getBoundingClientRect = () => new DOMRect(box.x, box.y, box.width, box.height);
  // jsdom has no layout: every placed box counts as drawn.
  element.checkVisibility = () => true;
}

function nextFrames(count = 3): Promise<void> {
  return new Promise((resolve) => {
    const step = (left: number) => (left === 0 ? resolve() : requestAnimationFrame(() => step(left - 1)));
    step(count);
  });
}

function pageSurface(): HTMLElement {
  const surface = document.createElement("div");
  boxAt(surface, PAGE);
  document.body.append(surface);
  return surface;
}

function popup(role: string): HTMLElement {
  const positioner = document.createElement("div");
  positioner.setAttribute("data-popper-positioner", "");
  const content = document.createElement("div");
  content.setAttribute("role", role);
  positioner.append(content);
  // The popup touches the top of the page area, as the page header's "Back" tooltip does.
  boxAt(positioner, { x: 100, y: 30, width: 60, height: 28 });
  boxAt(content, { x: 100, y: 30, width: 60, height: 28 });
  return positioner;
}

afterEach(() => {
  document.body.replaceChildren();
});

it("keeps the page shown while a tooltip touches it, but hides it under a menu", async () => {
  const placed: (LivePageBounds | null)[] = [];
  const tracker = trackLivePagePlacement(pageSurface(), (bounds) => placed.push(bounds));
  tracker.setShown(true);
  await nextFrames();
  expect(placed.at(-1)).toEqual(PAGE);

  const tooltip = popup("tooltip");
  document.body.append(tooltip);
  await nextFrames();
  expect(placed).not.toContain(null);
  expect(placed.at(-1)).toEqual(PAGE);

  tooltip.remove();
  document.body.append(popup("menu"));
  await nextFrames();
  expect(placed.at(-1)).toBeNull();
  tracker.stop();
});
