import { fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SettingsVelmTab } from "./SettingsVelmTab";
import type { VelmSettings } from "./velm-embed-protocol";
import {
  provideVelmSettings,
  publishVelmSettings,
  publishVelmSettingsPhase,
  velmStartRequested,
} from "./velm-settings";

const offered: VelmSettings = {
  rows: [
    { key: "align_objects", section: "Board", label: "Align objects", description: "Show guides.", fallback: true },
    { key: "snap_to_grid", section: "Board", label: "Snap to grid", description: "", fallback: false },
    { key: "minimap", section: "View", label: "Minimap", description: "Show the map.", fallback: true },
  ],
  values: { align_objects: false, snap_to_grid: true },
  revision: "r1",
  error: null,
};

let unlink: (() => void) | null = null;

function link(set = vi.fn(() => true), refresh = vi.fn(() => true)) {
  unlink = provideVelmSettings({ set, refresh });
  return { set, refresh };
}

afterEach(() => {
  unlink?.();
  unlink = null;
});

describe("Velm's section of the settings page", () => {
  it("starts Velm in the background and says so while it reads the settings", () => {
    const velm = link();
    publishVelmSettingsPhase("starting");
    render(() => <SettingsVelmTab onOpenVelm={vi.fn()} />);

    expect(screen.getByRole("status")).toHaveTextContent("Starting Velm to read its settings");
    expect(velmStartRequested()).toBe(true);
    expect(velm.refresh).toHaveBeenCalledTimes(1);
  });

  it("offers to open Velm when it cannot start", () => {
    link();
    publishVelmSettingsPhase("unavailable");
    const onOpenVelm = vi.fn();
    render(() => <SettingsVelmTab onOpenVelm={onOpenVelm} />);

    expect(screen.getByRole("alert")).toHaveTextContent("Velm is not running, so its settings cannot be changed now.");
    fireEvent.click(screen.getByRole("button", { name: "Open Velm" }));
    expect(onOpenVelm).toHaveBeenCalledWith(screen.getByRole("button", { name: "Open Velm" }));
  });

  it("shows each setting under Velm's own sections and changes one through Velm", async () => {
    const velm = link();
    publishVelmSettingsPhase("ready");
    publishVelmSettings(offered);
    render(() => <SettingsVelmTab onOpenVelm={vi.fn()} />);

    expect(screen.getByRole("heading", { name: "Board" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "View" })).toBeInTheDocument();
    const align = screen.getByRole("switch", { name: "Align objects" });
    const snap = screen.getByRole("switch", { name: "Snap to grid" });
    const minimap = screen.getByRole("switch", { name: "Minimap" });
    expect(align).not.toBeChecked();
    expect(snap).toBeChecked();
    expect(minimap).toBeChecked();
    expect(align).toHaveAccessibleDescription("Show guides.");

    fireEvent.click(align);
    expect(velm.set).toHaveBeenCalledWith("align_objects", true);
    await vi.waitFor(() => expect(align).toBeChecked());
    expect(align).toBeEnabled();
    expect(snap).toBeEnabled();

    publishVelmSettings({ ...offered, values: { ...offered.values, align_objects: true }, revision: "r2" });
    await Promise.resolve();
    expect(align).toBeChecked();
    expect(screen.getByRole("switch", { name: "Align objects" })).toBe(align);
  });

  it("keeps the switch and its focus when Velm answers, so a keyboard user can go on", async () => {
    link();
    publishVelmSettingsPhase("ready");
    publishVelmSettings(offered);
    render(() => <SettingsVelmTab onOpenVelm={vi.fn()} />);
    const minimap = screen.getByRole("switch", { name: "Minimap" });
    minimap.focus();

    fireEvent.click(minimap);
    publishVelmSettings({ ...offered, values: { ...offered.values, minimap: false }, revision: "r2" });

    await vi.waitFor(() => expect(minimap).not.toBeChecked());
    expect(screen.getByRole("switch", { name: "Minimap" })).toBe(minimap);
    expect(minimap).toHaveFocus();
  });

  it("puts a switch back and shows Velm's reason when the change is refused", async () => {
    link();
    publishVelmSettingsPhase("ready");
    publishVelmSettings(offered);
    render(() => <SettingsVelmTab onOpenVelm={vi.fn()} />);
    const snap = screen.getByRole("switch", { name: "Snap to grid" });

    fireEvent.click(snap);
    await vi.waitFor(() => expect(snap).not.toBeChecked());
    publishVelmSettings({ ...offered, error: "Velm could not save that: the server refused it." });

    await vi.waitFor(() => expect(snap).toBeChecked());
    expect(snap).toBeEnabled();
    expect(screen.getByRole("alert")).toHaveTextContent("Velm could not save that: the server refused it.");
  });

  it("keeps the switches still while Velm restarts", async () => {
    const velm = link();
    publishVelmSettingsPhase("ready");
    publishVelmSettings(offered);
    render(() => <SettingsVelmTab onOpenVelm={vi.fn()} />);
    publishVelmSettingsPhase("starting");

    await vi.waitFor(() => {
      for (const control of screen.getAllByRole("switch")) expect(control).toBeDisabled();
    });
    fireEvent.click(screen.getByRole("switch", { name: "Minimap" }));
    expect(velm.set).not.toHaveBeenCalled();
    expect(screen.getByRole("switch", { name: "Minimap" })).toBeChecked();
  });

  it("changes nothing when no Velm page is there to take the change", async () => {
    const velm = link(vi.fn(() => false));
    publishVelmSettingsPhase("ready");
    publishVelmSettings(offered);
    render(() => <SettingsVelmTab onOpenVelm={vi.fn()} />);
    const snap = screen.getByRole("switch", { name: "Snap to grid" });

    fireEvent.click(snap);
    expect(velm.set).toHaveBeenCalledWith("snap_to_grid", false);
    await Promise.resolve();
    await Promise.resolve();
    expect(snap).toBeChecked();
    expect(snap).toBeEnabled();
  });

  it("forgets the settings when the Velm page goes away", () => {
    link();
    publishVelmSettingsPhase("ready");
    publishVelmSettings(offered);
    unlink?.();
    unlink = null;
    render(() => <SettingsVelmTab onOpenVelm={vi.fn()} />);

    expect(screen.queryByRole("switch")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("Starting Velm to read its settings");
  });
});
