import { describe, expect, it } from "vitest";
import { rustWhatsAppEnabled } from "./whatsapp";

describe("rustWhatsAppEnabled", () => {
  it("is off by default", () => {
    expect(rustWhatsAppEnabled({})).toBe(false);
  });
  it("needs the Rust core too", () => {
    expect(rustWhatsAppEnabled({ CODEBOT_RUST_WHATSAPP: "1" })).toBe(false);
  });
  it("reads the flag", () => {
    expect(rustWhatsAppEnabled({ CODEBOT_RUST_WHATSAPP: " On ", CODEBOT_RUST_CORE: "1" })).toBe(true);
    expect(rustWhatsAppEnabled({ CODEBOT_RUST_WHATSAPP: "0", CODEBOT_RUST_CORE: "1" })).toBe(false);
  });
});
