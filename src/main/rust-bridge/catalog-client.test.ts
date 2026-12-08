import { existsSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  catalogApi,
  RustCatalogClient,
  RustCatalogError,
  resolveCatalogProbeBinary,
  rustCatalogEnabled,
} from "./catalog";

describe("rust catalog adapter", () => {
  it("is off unless the flag is set", () => {
    expect(rustCatalogEnabled({})).toBe(false);
    expect(rustCatalogEnabled({ CODEBOT_RUST_CATALOG: "0" })).toBe(false);
    expect(rustCatalogEnabled({ CODEBOT_RUST_CATALOG: "1" })).toBe(true);
    expect(rustCatalogEnabled({ CODEBOT_RUST_CATALOG: " On " })).toBe(true);
  });

  it("uses the override path first", () => {
    expect(resolveCatalogProbeBinary({ CODEBOT_CATALOG_PROBE_BIN: "/x/probe" })).toBe("/x/probe");
  });

  const binary = resolveCatalogProbeBinary();
  it.skipIf(!existsSync(binary))("talks to the real catalog-probe", async () => {
    const client = new RustCatalogClient(binary);
    try {
      const api = catalogApi(client);
      expect(await api.skillFrontmatter("---\nname: a\ndescription: d\n---\n", "a")).toEqual({ description: "d" });
      expect(await api.isUnsafeArchivePath("../x")).toBe(true);
      await expect(client.request("catalog:nope", {})).rejects.toBeInstanceOf(RustCatalogError);
    } finally {
      client.stop();
    }
  });
});
