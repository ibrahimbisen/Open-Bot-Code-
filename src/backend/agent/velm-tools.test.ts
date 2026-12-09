import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import { z } from "zod";
import type { DynamicToolResult } from "../protocol";
import { advertisedJsonSchema } from "./advertised-json-schema";
import velmToolJson from "./velm-tool-definitions.json";
import {
  handleVelmTool,
  readVelmToolDefinitions,
  setVelmToolPort,
  VELM_TOOL_DEFINITIONS,
  VELM_TOOL_NAMES,
  VELM_TOOLS_UNAVAILABLE,
  type VelmToolPort,
  velmToolDefinitions,
  velmToolsAvailable,
} from "./velm-tools";

/** `codebot_velm_tools::TOOL_NAMES`, in its order. */
const RUST_TOOL_NAMES = [
  "velm_list_boards",
  "velm_read_board",
  "velm_open_board",
  "velm_create_board",
  "velm_add_items",
  "velm_update_items",
  "velm_delete_items",
  "velm_arrange_items",
  "velm_export_board",
  "velm_import_miro",
];

const ok = (value: string): DynamicToolResult => ({
  success: true,
  contentItems: [{ type: "inputText", text: value }],
});

function errorOf(result: DynamicToolResult | null): string {
  const [first] = result?.contentItems ?? [];
  if (first?.type !== "inputText") throw new Error("no text answer");
  return z.object({ error: z.string() }).parse(JSON.parse(first.text)).error;
}

describe("Velm tool definitions", () => {
  it("are the nine tools the Rust crate writes, in its order", () => {
    expect(readVelmToolDefinitions(velmToolJson).map((tool) => tool.name)).toEqual(RUST_TOOL_NAMES);
    expect(VELM_TOOL_DEFINITIONS.map((tool) => tool.name)).toEqual(RUST_TOOL_NAMES);
    expect([...VELM_TOOL_NAMES]).toEqual(RUST_TOOL_NAMES);
  });

  it("refuse a file of another shape", () => {
    expect(() => readVelmToolDefinitions([])).toThrow();
    expect(() =>
      readVelmToolDefinitions([{ name: "velm_x", description: "d", inputSchema: { type: "object" } }]),
    ).toThrow();
  });

  it("advertise every property, the required ones and nothing else, as the Rust schema says", () => {
    for (const json of readVelmToolDefinitions(velmToolJson)) {
      const definition = VELM_TOOL_DEFINITIONS.find((tool) => tool.name === json.name);
      if (!definition) throw new Error(`${json.name} is missing`);
      const advertised = advertisedJsonSchema(z.strictObject(definition.shape));
      const properties = z.record(z.string(), z.record(z.string(), z.unknown())).parse(advertised.properties);
      expect(Object.keys(properties), json.name).toEqual(Object.keys(json.inputSchema.properties));
      expect(advertised.required ?? [], json.name).toEqual(json.inputSchema.required ?? []);
      expect(advertised.additionalProperties, json.name).toBe(false);
      for (const [name, property] of Object.entries(json.inputSchema.properties)) {
        expect(properties[name]?.description, `${json.name}.${name}`).toBe(property.description);
        expect(properties[name]?.type, `${json.name}.${name}`).toEqual(property.type);
        expect(properties[name]?.enum, `${json.name}.${name}`).toEqual(property.enum);
      }
    }
  });

  it("go in the catalog only where the tools can run", () => {
    expect(velmToolDefinitions(false)).toEqual([]);
    expect(velmToolDefinitions(true)).toBe(VELM_TOOL_DEFINITIONS);
  });

  it("can run with Velm on, on macOS or Windows, and the Rust core on", () => {
    const on = { CODEBOT_VELM: "1", CODEBOT_RUST_CORE: "1" };
    expect(velmToolsAvailable(on, "darwin")).toBe(true);
    expect(velmToolsAvailable({ CODEBOT_VELM: "yes", CODEBOT_RUST_CORE: "on" }, "win32")).toBe(true);
    expect(velmToolsAvailable(on, "linux")).toBe(false);
    expect(velmToolsAvailable({ CODEBOT_VELM: "1" }, "darwin")).toBe(false);
    expect(velmToolsAvailable({ CODEBOT_RUST_CORE: "1" }, "darwin")).toBe(false);
    expect(velmToolsAvailable({ CODEBOT_VELM: "0", CODEBOT_RUST_CORE: "1" }, "darwin")).toBe(false);
  });
});

describe("handleVelmTool", () => {
  it("leaves other tools alone", async () => {
    const port: VelmToolPort = { call: vi.fn(async () => ok("{}")) };
    expect(await Effect.runPromise(handleVelmTool("crm_find", {}, port))).toBeNull();
    expect(port.call).not.toHaveBeenCalled();
  });

  it("says Velm is unavailable when no core port is installed", async () => {
    setVelmToolPort(null);
    const result = await Effect.runPromise(handleVelmTool("velm_list_boards", {}));
    expect(result?.success).toBe(false);
    expect(errorOf(result)).toBe(VELM_TOOLS_UNAVAILABLE);
  });

  it("forwards the call and gives back the core's answer as it is, pictures included", async () => {
    const picture: DynamicToolResult = {
      success: true,
      contentItems: [
        { type: "inputText", text: '{"format":"png"}' },
        { type: "inputImage", imageUrl: "data:image/png;base64,AAAA" },
      ],
    };
    const call = vi.fn(async () => picture);
    setVelmToolPort({ call });
    try {
      const args = { board: "Plan", format: "png" };
      expect(await Effect.runPromise(handleVelmTool("velm_export_board", args))).toEqual(picture);
      expect(call).toHaveBeenCalledWith("velm_export_board", args);
      await Effect.runPromise(handleVelmTool("velm_list_boards", undefined));
      expect(call).toHaveBeenLastCalledWith("velm_list_boards", {});
    } finally {
      setVelmToolPort(null);
    }
  });

  it("turns a port that throws into an answer", async () => {
    const port: VelmToolPort = {
      call: async () => {
        throw new Error("socket closed");
      },
    };
    const result = await Effect.runPromise(handleVelmTool("velm_read_board", { board: "x" }, port));
    expect(result?.success).toBe(false);
    expect(errorOf(result)).toBe("Velm could not be reached (socket closed).");
  });
});
