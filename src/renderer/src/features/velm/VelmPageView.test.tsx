import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { VelmPageView } from "./VelmPageView";
import type { VelmSessionView } from "./velm-session";

const frame = { url: "http://localhost:3000/velm/boards.html?embed=1", key: 1 };

function view(overrides: Partial<VelmSessionView>): VelmSessionView {
  return {
    frame,
    live: false,
    cover: null,
    reconnecting: false,
    retrying: false,
    reloading: false,
    presenting: false,
    board: null,
    ...overrides,
  };
}

function renderView(value: VelmSessionView) {
  const handlers = { onBack: vi.fn(), onRetry: vi.fn(), onReload: vi.fn(), onFrame: vi.fn(), onFrameLoad: vi.fn() };
  render(() => <VelmPageView view={value} frame="window" {...handlers} />);
  return handlers;
}

afterEach(() => {
  Reflect.deleteProperty(HTMLElement.prototype, "showPopover");
  Reflect.deleteProperty(HTMLElement.prototype, "requestFullscreen");
  Reflect.deleteProperty(document, "fullscreenEnabled");
  Reflect.deleteProperty(document, "fullscreenElement");
  Reflect.deleteProperty(document, "exitFullscreen");
});

function fakeFullScreen(options: { refuse?: boolean } = {}) {
  let current: Element | null = null;
  const requested: string[] = [];
  const exits: string[] = [];
  const change = (next: Element | null) => {
    current = next;
    document.dispatchEvent(new Event("fullscreenchange"));
  };
  Object.defineProperty(document, "fullscreenEnabled", { configurable: true, value: true });
  Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => current });
  Object.defineProperty(document, "exitFullscreen", {
    configurable: true,
    value: async () => {
      exits.push(current instanceof HTMLElement ? current.className : "none");
      change(null);
    },
  });
  Object.defineProperty(HTMLElement.prototype, "requestFullscreen", {
    configurable: true,
    value(this: HTMLElement) {
      requested.push(this.className);
      if (options.refuse) return Promise.reject(new TypeError("Permissions check failed"));
      change(this);
      return Promise.resolve();
    },
  });
  return { requested, exits, leave: () => change(null) };
}

function recordPopovers(): string[] {
  const calls: string[] = [];
  Object.defineProperty(HTMLElement.prototype, "showPopover", {
    configurable: true,
    value(this: HTMLElement) {
      calls.push(`${this.className} ${this.getAttribute("popover")}`);
    },
  });
  return calls;
}

describe("the Velm page states", () => {
  it("offers a reload when the board view does not answer", () => {
    const handlers = renderView(view({ cover: { kind: "silent" } }));

    expect(screen.getByRole("alert")).toHaveTextContent("Velm does not respond");
    fireEvent.click(screen.getByRole("button", { name: "Reload Velm" }));
    expect(handlers.onReload).toHaveBeenCalledTimes(1);
  });

  it("explains each problem the board view reports", () => {
    renderView(view({ cover: { kind: "failed", failure: "init-timeout", detail: null } }));

    expect(screen.getByRole("alert")).toHaveTextContent(
      "The board view did not get its connection details in time. Reload Velm to try again.",
    );
  });

  it("keeps the board usable while it connects again", () => {
    renderView(view({ live: true, reconnecting: true }));

    expect(screen.getByRole("status")).toHaveTextContent("Connecting again");
    expect(screen.getByTitle("Velm boards")).not.toHaveAttribute("inert");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("offers no action where the app cannot help", () => {
    renderView(view({ frame: null, cover: { kind: "unavailable" } }));

    expect(screen.getByRole("alert")).toHaveTextContent("Velm is not available");
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("shows the retry as busy while velmd starts again", () => {
    const handlers = renderView(view({ live: true, cover: { kind: "down", detail: null }, retrying: true }));

    const retry = screen.getByRole("button", { name: "Try again" });
    fireEvent.click(retry);

    expect(retry).toHaveAttribute("aria-busy", "true");
    expect(handlers.onRetry).not.toHaveBeenCalled();
    expect(screen.getByTitle("Velm boards")).toHaveAttribute("inert");
  });

  it("puts the board over the whole window while Velm presents, and gives the window back after", async () => {
    const calls = recordPopovers();
    const [presenting, setPresenting] = createSignal(false);
    const handlers = { onBack: vi.fn(), onRetry: vi.fn(), onReload: vi.fn(), onFrame: vi.fn(), onFrameLoad: vi.fn() };
    render(() => <VelmPageView view={view({ live: true, presenting: presenting() })} frame="window" {...handlers} />);
    const board = screen.getByTitle("Velm boards");
    const page = screen.getByRole("region", { name: "Velm" });

    expect(page).not.toHaveAttribute("data-presenting");
    expect(calls).toEqual([]);

    setPresenting(true);
    await vi.waitFor(() => expect(calls).toEqual(["velm-surface manual"]));
    expect(page).toHaveAttribute("data-presenting");
    expect(board).toHaveFocus();

    setPresenting(false);
    await vi.waitFor(() => expect(page).not.toHaveAttribute("data-presenting"));
    expect(screen.getByTitle("Velm boards")).toBeVisible();
    expect(calls).toEqual(["velm-surface manual"]);
  });

  it("puts the window in full screen while Velm presents, and ends the presentation when the window leaves it", async () => {
    const popovers = recordPopovers();
    const screenState = fakeFullScreen();
    const [presenting, setPresenting] = createSignal(false);
    const onEndPresentation = vi.fn();
    render(() => (
      <VelmPageView
        view={view({ live: true, presenting: presenting() })}
        frame="window"
        onBack={vi.fn()}
        onRetry={vi.fn()}
        onReload={vi.fn()}
        onFrame={vi.fn()}
        onFrameLoad={vi.fn()}
        onEndPresentation={onEndPresentation}
      />
    ));
    const board = screen.getByTitle("Velm boards");

    setPresenting(true);
    await vi.waitFor(() => expect(screenState.requested).toEqual(["velm-surface"]));
    await vi.waitFor(() => expect(board).toHaveFocus());
    expect(popovers).toEqual([]);

    screenState.leave();
    expect(onEndPresentation).toHaveBeenCalledTimes(1);
    setPresenting(false);
    await vi.waitFor(() => expect(screen.getByRole("region", { name: "Velm" })).not.toHaveAttribute("data-presenting"));
    expect(screenState.exits).toEqual([]);

    setPresenting(true);
    await vi.waitFor(() => expect(screenState.requested).toEqual(["velm-surface", "velm-surface"]));
    await vi.waitFor(() => expect(document.fullscreenElement).not.toBeNull());
    setPresenting(false);
    await vi.waitFor(() => expect(screenState.exits).toEqual(["velm-surface"]));
    expect(onEndPresentation).toHaveBeenCalledTimes(1);
    expect(popovers).toEqual([]);
  });

  it("fills the window instead when full screen is refused", async () => {
    const popovers = recordPopovers();
    const screenState = fakeFullScreen({ refuse: true });
    const [presenting, setPresenting] = createSignal(false);
    const handlers = { onBack: vi.fn(), onRetry: vi.fn(), onReload: vi.fn(), onFrame: vi.fn(), onFrameLoad: vi.fn() };
    render(() => <VelmPageView view={view({ live: true, presenting: presenting() })} frame="window" {...handlers} />);

    setPresenting(true);
    await vi.waitFor(() => expect(popovers).toEqual(["velm-surface manual"]));
    expect(screenState.requested).toEqual(["velm-surface"]);
    expect(screen.getByTitle("Velm boards")).toHaveFocus();
    setPresenting(false);
    await vi.waitFor(() => expect(screen.getByRole("region", { name: "Velm" })).not.toHaveAttribute("data-presenting"));
    expect(screen.getByTitle("Velm boards")).toBeVisible();
  });

  it("offers Velm's commands in the header once the board view is live", async () => {
    const onCommand = vi.fn();
    const onOpenSettings = vi.fn();
    const [live, setLive] = createSignal(false);
    const handlers = { onBack: vi.fn(), onRetry: vi.fn(), onReload: vi.fn(), onFrame: vi.fn(), onFrameLoad: vi.fn() };
    render(() => (
      <VelmPageView
        view={view({ live: live() })}
        frame="window"
        {...handlers}
        onCommand={onCommand}
        onOpenSettings={onOpenSettings}
      />
    ));
    expect(screen.queryByRole("button", { name: "Velm commands" })).toBeNull();
    setLive(true);

    const menu = await screen.findByRole("button", { name: "Velm commands" });
    fireEvent.keyDown(menu, { key: "Enter" });
    const items = await screen.findAllByRole("menuitem");
    expect(items.map((item) => item.textContent)).toEqual([
      "Commands",
      "Presentation mode",
      "Keyboard shortcuts",
      "Documentation",
      "About Velm",
      "Velm settings",
    ]);
    fireEvent.keyDown(screen.getByRole("menuitem", { name: "Keyboard shortcuts" }), { key: "Enter" });
    await vi.waitFor(() => expect(onCommand).toHaveBeenCalledWith("KeyboardShortcuts"));
    expect(screen.getByTitle("Velm boards")).toHaveFocus();

    fireEvent.keyDown(menu, { key: "Enter" });
    fireEvent.keyDown(await screen.findByRole("menuitem", { name: "Velm settings" }), { key: "Enter" });
    await vi.waitFor(() => expect(onOpenSettings).toHaveBeenCalledTimes(1));
    expect(onCommand).toHaveBeenCalledTimes(1);
  });

  it("shows the reload as busy while the page pushes its edits", () => {
    renderView(view({ live: true, reloading: true }));
    expect(screen.getByRole("button", { name: "Reload Velm" })).toHaveAttribute("aria-busy", "true");
    cleanup();
    renderView(view({ live: true, cover: { kind: "failed", failure: "internal", detail: null }, reloading: true }));
    expect(screen.getByRole("button", { name: "Reload Velm" })).toHaveAttribute("aria-busy", "true");
  });
});
