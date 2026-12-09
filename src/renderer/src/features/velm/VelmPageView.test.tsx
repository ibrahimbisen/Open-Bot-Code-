import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";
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
    board: null,
    ...overrides,
  };
}

function renderView(value: VelmSessionView) {
  const handlers = { onBack: vi.fn(), onRetry: vi.fn(), onReload: vi.fn(), onFrame: vi.fn(), onFrameLoad: vi.fn() };
  render(() => <VelmPageView view={value} frame="window" {...handlers} />);
  return handlers;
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

  it("shows the reload as busy while the page pushes its edits", () => {
    renderView(view({ live: true, reloading: true }));
    expect(screen.getByRole("button", { name: "Reload Velm" })).toHaveAttribute("aria-busy", "true");
    cleanup();
    renderView(view({ live: true, cover: { kind: "failed", failure: "internal", detail: null }, reloading: true }));
    expect(screen.getByRole("button", { name: "Reload Velm" })).toHaveAttribute("aria-busy", "true");
  });
});
