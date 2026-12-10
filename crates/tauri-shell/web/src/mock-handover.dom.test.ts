import { describe, expect, it, vi } from "vitest";
import { handOverFirst } from "./mock-handover";

describe("one mock for the start-up and the playground", () => {
  it("hands the first mock to the playground's first plain call, then makes new ones", () => {
    let made = 0;
    const make = vi.fn((options?: { name: string }) => {
      made += 1;
      return { serial: made, options };
    });
    const mocks = handOverFirst(make);
    expect(make).toHaveBeenCalledTimes(1);
    expect(mocks.next()).toBe(mocks.first);
    expect(make).toHaveBeenCalledTimes(1);
    const second = mocks.next();
    expect(second).not.toBe(mocks.first);
    expect(second.serial).toBe(2);
  });

  it("makes a new mock for a call with options, and keeps the first for a later plain call", () => {
    const make = vi.fn((options?: { name: string }) => ({ options }));
    const mocks = handOverFirst(make);
    const landing = mocks.next({ name: "landing" });
    expect(landing).not.toBe(mocks.first);
    expect(landing.options).toEqual({ name: "landing" });
    expect(mocks.next()).toBe(mocks.first);
    expect(make).toHaveBeenCalledTimes(2);
  });
});
