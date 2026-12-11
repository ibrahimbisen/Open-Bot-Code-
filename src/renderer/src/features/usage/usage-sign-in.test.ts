import { accountUsageProviderRows } from "@codebot/ui/features/account/account-usage-view";
import { describe, expect, it } from "vitest";

describe("accountUsageProviderRows sign-in", () => {
  it("marks a failed read that needs a new sign-in", () => {
    const rows = accountUsageProviderRows({
      limits: [{ id: "kimi", primary: null, secondary: null, readFailed: true, signInRequired: true }],
    });
    expect(rows[0]?.readFailed).toBe(true);
    expect(rows[0]?.signInRequired).toBe(true);
  });

  it("does not ask for a sign-in after a plain failed read", () => {
    const rows = accountUsageProviderRows({
      limits: [{ id: "kimi", primary: null, secondary: null, readFailed: true }],
    });
    expect(rows[0]?.signInRequired).toBe(false);
  });
});
