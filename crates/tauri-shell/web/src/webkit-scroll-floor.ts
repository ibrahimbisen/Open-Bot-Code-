import { isWebKitEngine } from "./webkit-engine";

const SCROLLER = ".conversation-scroll, .direct-message-list";
const LIST = ".virtual-chat-list";

function sizesToRows(list: HTMLElement): boolean {
  return list.style.height === "" || list.style.height === "auto";
}

function rowsHeight(list: HTMLElement): number {
  const box = list.getBoundingClientRect();
  const style = getComputedStyle(list);
  let end = box.top + Number.parseFloat(style.borderTopWidth) + Number.parseFloat(style.paddingTop);
  for (const row of list.children) {
    const { position } = getComputedStyle(row);
    if (position !== "absolute" && position !== "fixed") end = Math.max(end, row.getBoundingClientRect().bottom);
  }
  const height = end - box.top + Number.parseFloat(style.paddingBottom) + Number.parseFloat(style.borderBottomWidth);
  return Math.round(height * 64) / 64;
}

export function installScrollFloor(doc: Document = document, userAgent = navigator.userAgent): () => void {
  if (!isWebKitEngine(userAgent)) return () => undefined;
  const lists = new Map<HTMLElement, MutationObserver>();
  const owners = new WeakMap<Element, HTMLElement>();

  const release = (list: HTMLElement): void => {
    if (list.style.minHeight !== "") list.style.removeProperty("min-height");
  };

  const forget = (list: HTMLElement): void => {
    lists.get(list)?.disconnect();
    lists.delete(list);
    resized.unobserve(list);
    for (const row of list.children) resized.unobserve(row);
    release(list);
  };

  const hold = (list: HTMLElement): void => {
    if (!list.isConnected) {
      forget(list);
      return;
    }
    if (!sizesToRows(list)) {
      release(list);
      return;
    }
    const height = rowsHeight(list);
    if (Number.parseFloat(list.style.minHeight) !== height) list.style.minHeight = `${height}px`;
  };

  const resized = new ResizeObserver((entries) => {
    const touched = new Set<HTMLElement>();
    for (const { target } of entries) {
      const list = owners.get(target);
      if (!list) continue;
      if (!target.isConnected) resized.unobserve(target);
      touched.add(list);
    }
    for (const list of touched) hold(list);
  });

  const observe = (list: HTMLElement, element: Element): void => {
    owners.set(element, list);
    resized.observe(element);
  };

  const watch = (list: HTMLElement): void => {
    if (lists.has(list)) return;
    const changes = new MutationObserver((records) => {
      for (const record of records) {
        for (const node of record.addedNodes) if (node instanceof Element) observe(list, node);
        for (const node of record.removedNodes) if (node instanceof Element) resized.unobserve(node);
      }
      hold(list);
    });
    lists.set(list, changes);
    changes.observe(list, { childList: true, attributes: true, attributeFilter: ["class", "style"] });
    observe(list, list);
    for (const row of list.children) observe(list, row);
    hold(list);
  };

  const onScroll = (event: Event): void => {
    const scroller = event.target;
    if (!(scroller instanceof HTMLElement) || !scroller.matches(SCROLLER)) return;
    for (const list of scroller.querySelectorAll<HTMLElement>(LIST)) {
      if (list.closest(SCROLLER) === scroller) watch(list);
    }
  };

  doc.addEventListener("scroll", onScroll, { capture: true, passive: true });
  return () => {
    doc.removeEventListener("scroll", onScroll, { capture: true });
    for (const list of [...lists.keys()]) forget(list);
  };
}
