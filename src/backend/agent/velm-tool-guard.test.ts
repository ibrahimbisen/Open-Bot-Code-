import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { z } from "zod";
import type { DynamicToolResult } from "../protocol";
import { VELM_REFUSALS, type VelmToolCaller, velmToolRefusal } from "./velm-tool-guard";

function errorOf(result: DynamicToolResult | null): string {
  const [first] = result?.contentItems ?? [];
  if (result?.success !== false || first?.type !== "inputText") throw new Error("not a failure");
  return z.object({ error: z.string() }).parse(JSON.parse(first.text)).error;
}

function caller(answers: { remote?: boolean; visible?: boolean; external?: boolean }, asked: string[]): VelmToolCaller {
  return {
    fromRemoteMember: () => {
      asked.push("remote");
      return answers.remote === true;
    },
    visibleToMembers: () => {
      asked.push("visible");
      return answers.visible === true;
    },
    externalOrChannel: () => {
      asked.push("external");
      return answers.external === true;
    },
  };
}

describe("velmToolRefusal", () => {
  it("refuses like the CRM, in its order, asking a check only when the ones before passed", () => {
    const cases = [
      { answers: { remote: true, visible: true, external: true }, error: VELM_REFUSALS.fromRemoteMember, asked: 1 },
      { answers: { visible: true, external: true }, error: VELM_REFUSALS.visibleToMembers, asked: 2 },
      { answers: { external: true }, error: VELM_REFUSALS.externalOrChannel, asked: 3 },
    ];
    for (const { answers, error, asked } of cases) {
      const seen: string[] = [];
      expect(errorOf(velmToolRefusal(caller(answers, seen)))).toBe(error);
      expect(seen).toEqual(["remote", "visible", "external"].slice(0, asked));
    }
  });

  it("lets an own chat of an agent that only its owners see through", () => {
    const seen: string[] = [];
    expect(velmToolRefusal(caller({}, seen))).toBeNull();
    expect(seen).toEqual(["remote", "visible", "external"]);
  });

  it("words each refusal as the Rust tool router does", () => {
    const rust = readFileSync(new URL("../../../crates/runtime/src/tools/net/velm.rs", import.meta.url), "utf8");
    for (const text of Object.values(VELM_REFUSALS)) expect(rust).toContain(JSON.stringify(text));
  });
});
