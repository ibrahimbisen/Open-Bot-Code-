// @vitest-environment node
// QA-BD: reference outputs of the TS `CardValueScrub` for crates/browser/tests/qa_scrub.rs, which checks the Rust port
// (crates/browser/src/scrub.rs) against the same strings. Fake values only.
import { describe, expect, it } from "vitest";
import { CardValueScrub } from "../../backend/browser-cdp-snapshot";

describe("QA: CardValueScrub reference outputs", () => {
  it("hides a short typed secret next to a character that is neither \\p{L} nor \\p{N} (QA bug #10)", () => {
    const scrub = new CardValueScrub();
    scrub.addDocumentSecret("pw1", false);
    // U+24B6 CIRCLED LATIN CAPITAL LETTER A is So; U+093F DEVANAGARI VOWEL SIGN I is Mc. Both are Alphabetic in
    // Unicode (Other_Alphabetic) but not letters, so the TS lookarounds (?<![\p{L}\p{N}]) / (?![\p{L}\p{N}]) let them by.
    expect(scrub.text("Ⓐpw1")).toBe("Ⓐ•••");
    expect(scrub.text("pw1ि")).toBe("•••ि");
    expect(scrub.text("apw1")).toBe("apw1");
    expect(scrub.text("-pw1-")).toBe("-•••-");
  });

  it("agrees on JS whitespace separators and digit boundaries", () => {
    const scrub = new CardValueScrub();
    scrub.add("4242424242424242", "737");
    expect(scrub.text("4242 4242 4242　4242")).toBe("•••• 4242");
    expect(scrub.text("x737y 1737 7370")).toBe("x•••y 1737 7370");
  });
});
