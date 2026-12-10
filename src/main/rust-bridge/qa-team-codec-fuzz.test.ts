// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: fuzz values are JSON of any shape on purpose.
// biome-ignore-all lint/suspicious/noExplicitAny: fuzz values are JSON of any shape on purpose.
// biome-ignore-all lint/plugin: the probe takes and gives generic JSON.
// QA (QA-WT): fuzz-style differential of the Team protocol codecs, TypeScript against the Rust port, beyond the
// recorded fixtures. Seeded random mutations of the fixture samples (and random headers, tokens, ranges and binary
// chunks) go through the TypeScript functions and, as the same JSON text, through `team-probe` (the `team:*` methods of
// crates/team/src/dispatch.rs). Answers and error messages must be equal. QA_FUZZ_CASES and QA_FUZZ_SEED change the
// size and the seed (a mismatch names the seed and the case, so it can be run again).
import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  decodeTeamProtocolSupportExpanded,
  TEAM_CURRENT_CAPABILITIES,
  teamCapabilitiesForProtocol,
  teamCapabilityHeaders,
} from "@codebot/contracts/team-protocol/current";
import {
  decodeTeamProtocolSupportV1,
  decodeTeamProtocolV1ClientEvent,
  encodeTeamProtocolV1ClientEvent,
  highestCommonTeamProtocol,
  teamProtocolUpdateDirection,
} from "@codebot/contracts/team-protocol/v1";
import {
  decodeTeamProtocolV1CurrentClientEvent,
  encodeTeamProtocolV1CurrentClientEvent,
} from "@codebot/contracts/team-protocol/v1-adapter";
import { decodeTeamProtocolSupportV9 } from "@codebot/contracts/team-protocol/v9";
import { decodeTeamProtocolSupportV10 } from "@codebot/contracts/team-protocol/v10";
import {
  decodeTeamProtocolV2AuthFrame,
  decodeTeamProtocolV2EventFrame,
  decodeTeamProtocolV2FileChunk,
  decodeTeamProtocolV2FileControlFrame,
  decodeTeamProtocolV2RpcFrame,
  encodeTeamProtocolV2FileChunk,
  encodeTeamProtocolV2Frame,
} from "@codebot/contracts/team-protocol/webrtc-framing";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
// Not exported by @codebot/contracts (an internal module of the v4..v8 codecs).
import { decodeTeamProtocolSupportProviderAware } from "../../../packages/contracts/src/team-protocol/provider-aware-codec";
import { bearerToken, requestCapabilities, requestProtocol } from "../team-api/request-helpers";
import { onJsonLines } from "./json-lines";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const fixture = (name: string) => JSON.parse(readFileSync(join(root, "crates/team/tests/fixtures", name), "utf8"));
const target = process.env.CARGO_TARGET_DIR ?? "";
const probeBinary = join(target, "debug", process.platform === "win32" ? "team-probe.exe" : "team-probe");
const built = target !== "" && existsSync(probeBinary);
const CASES = Number(process.env.QA_FUZZ_CASES ?? 600);
const SEED = Number(process.env.QA_FUZZ_SEED ?? 20_261_209);

type Outcome = { ok: unknown } | { err: string } | { bad: string };

/** `team-probe` over JSON lines; `params` is JSON text, sent as is (so number forms and key order reach Rust). */
class Probe {
  readonly #child: ChildProcessWithoutNullStreams;
  readonly #pending = new Map<number, (reply: any) => void>();
  #next = 1;
  constructor(binary: string) {
    this.#child = spawn(binary, [], { stdio: ["pipe", "pipe", "pipe"] });
    this.#child.stderr.resume();
    onJsonLines(this.#child.stdout, (line) => {
      const reply = JSON.parse(line);
      const settle = this.#pending.get(reply.id);
      this.#pending.delete(reply.id);
      settle?.(reply);
    });
  }
  call(method: string, params: string): Promise<Outcome> {
    const id = this.#next++;
    return new Promise((resolve) => {
      // The probe skips a line it cannot read: answer for it after a while instead of waiting for ever.
      const timer = setTimeout(() => {
        this.#pending.delete(id);
        resolve({ bad: "no reply" });
      }, 20_000);
      this.#pending.set(id, (reply) => {
        clearTimeout(timer);
        if (!reply.error) resolve({ ok: reply.result });
        else if (reply.error.code === 1) resolve({ err: reply.error.message });
        else resolve({ bad: `${reply.error.code}: ${reply.error.message}` });
      });
      this.#child.stdin.write(`{"id":${id},"method":${JSON.stringify(method)},"params":${params}}\n`);
    });
  }
  stop() {
    this.#child.kill();
  }
}

// ------------------------------------------------------------------------------------------- random values
function random(seed: number) {
  let state = seed >>> 0;
  const next = () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4_294_967_296;
  };
  const int = (n: number) => Math.floor(next() * n);
  return { int, pick: <T>(items: readonly T[]): T => items[int(items.length)] as T, chance: (p: number) => next() < p };
}
type Rng = ReturnType<typeof random>;

const KEYS = [
  ...["type", "version", "requestId", "operation", "payload", "status", "error", "code", "message", "retryable"],
  ...["appVersion", "protocol", "minimum", "maximum", "capabilities", "absent", "includeConversations"],
  ...["botId", "agentId", "typing", "recipientMemberId", "transferId", "offset", "sequence", "event", "name", "size"],
  ...["__proto__", "constructor", "toString", "hasOwnProperty", "zz", ""],
];
const TEXTS = [
  ...["", "x", "a-b", "A", "é", " ", "\u0000", "﻿", "\u{1F600}", "1", " 1 ", "true", "null"],
  ...["a".repeat(64), "a".repeat(65), "b".repeat(128), "b".repeat(129), "c".repeat(512), "c".repeat(513)],
  ...["__proto__", "constructor", "toString", "request", "response", "event", "event-ack", "auth-init", "auth-ready"],
  ...["runtime-snapshot-request", "agent-event-scope", "team-typing", "team-direct-typing", "agent-runtime-snapshots"],
  ...["browser-control", "x-y", "Bad", "a--b", "1abc", "0.74.0"],
];
const NUMBERS = [0, 1, -1, 1.5, 2, 3, 7, 8, 9, 10, 11, 64, 255, 256, 400, 599, 600, 65_535, 65_536, 2 ** 31, 2 ** 32];
const EDGE_NUMBERS = [2 ** 53 - 1, 2 ** 53, 1e21, 1e-7, 5e-324];
const CHARS = [" ", "﻿", " ", "\t", " ", "é", "\u{1F600}", "A", "-", "_", ".", "/", "\u0085", "\n"];

function define(target: any, key: string | number, value: unknown) {
  Object.defineProperty(target, key, { value, enumerable: true, writable: true, configurable: true });
}

function randomValue(r: Rng, depth = 0): unknown {
  switch (r.int(depth > 2 ? 4 : 6)) {
    case 0:
      return null;
    case 1:
      return r.chance(0.5);
    case 2:
      return r.chance(0.9) ? r.pick(NUMBERS) : r.pick(EDGE_NUMBERS);
    case 3:
      return r.pick(TEXTS);
    case 4:
      return Array.from({ length: r.int(4) }, () => randomValue(r, depth + 1));
    default: {
      const record = {};
      for (let count = r.int(4); count > 0; count -= 1) define(record, r.pick(KEYS), randomValue(r, depth + 1));
      return record;
    }
  }
}

function editText(text: string, r: Rng): string {
  switch (r.int(6)) {
    case 0:
      return text + r.pick(CHARS);
    case 1:
      return r.pick(CHARS) + text;
    case 2:
      return text.toUpperCase();
    case 3: {
      const length = r.pick([0, 1, 63, 64, 65, 127, 128, 129, 255, 256, 257, 511, 512, 513, 4096, 4097]);
      return (text || "x").repeat(Math.ceil(length / Math.max(1, text.length))).slice(0, length);
    }
    case 4:
      return text.slice(0, r.int(text.length + 1));
    default:
      return text.replace(/-/gu, r.pick(["--", "_", ""]));
  }
}

const pathsOf = (value: unknown, path: (string | number)[] = [], out: (string | number)[][] = []) => {
  out.push(path);
  if (Array.isArray(value)) for (const [index, item] of value.entries()) pathsOf(item, [...path, index], out);
  else if (value && typeof value === "object")
    for (const [key, item] of Object.entries(value)) pathsOf(item, [...path, key], out);
  return out;
};
const at = (value: any, path: (string | number)[]) => path.reduce((node, key) => node?.[key], value);

/** One random change at a random place of a copy of `value` (JSON text in and out keeps "__proto__" keys own). */
function mutate(value: unknown, r: Rng): unknown {
  const holder: any = {};
  define(holder, "v", JSON.parse(JSON.stringify(value ?? null)));
  const all = pathsOf(holder.v);
  const path = r.pick(all);
  const parent = path.length === 0 ? holder : at(holder.v, path.slice(0, -1));
  const key = path.length === 0 ? "v" : (path[path.length - 1] as string | number);
  const current = parent[key];
  switch (r.int(7)) {
    case 0:
      if (path.length === 0) return randomValue(r);
      if (Array.isArray(parent)) parent.splice(key as number, 1);
      else delete parent[key];
      break;
    case 1:
      define(parent, key, randomValue(r));
      break;
    case 2:
      if (Array.isArray(current)) current.push(randomValue(r));
      else if (current && typeof current === "object") define(current, r.pick(KEYS), randomValue(r));
      else define(parent, key, randomValue(r));
      break;
    case 3:
      define(parent, key, typeof current === "string" ? editText(current, r) : r.pick(TEXTS));
      break;
    case 4:
      define(
        parent,
        key,
        typeof current === "number"
          ? r.pick([current + 1, current - 1, current * 2, current + 0.5, -current, 0])
          : r.pick(NUMBERS),
      );
      break;
    case 5:
      if (Array.isArray(current) && current.length > 0) current.push(current[r.int(current.length)]);
      else define(parent, key, r.pick([[], {}, "", 0, false, null]));
      break;
    default:
      define(parent, key, JSON.parse(JSON.stringify(at(holder.v, r.pick(all)) ?? null)));
  }
  return holder.v;
}

/** JSON text of `value`; some whole numbers are written as `1.0`, `1e0`, `10e-1` (the same number in JavaScript). */
function toText(value: unknown, r: Rng, numberForms: boolean): string {
  if (typeof value === "number") {
    if (numberForms && Number.isInteger(value) && Math.abs(value) < 1e15 && r.chance(0.2))
      return r.pick([`${value}.0`, `${value}e0`, `${value}E+0`, `${value * 10}e-1`]);
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) return `[${value.map((item) => toText(item, r, numberForms)).join(",")}]`;
  if (value && typeof value === "object")
    return `{${Object.entries(value)
      .map(([key, item]) => `${JSON.stringify(key)}:${toText(item, r, numberForms)}`)
      .join(",")}}`;
  return JSON.stringify(value) ?? "null";
}

const canonical = (value: unknown): unknown =>
  Array.isArray(value)
    ? value.map(canonical)
    : value && typeof value === "object"
      ? Object.fromEntries(
          Object.entries(value)
            .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
            .map(([key, item]) => [key, canonical(item)]),
        )
      : value;

/**
 * Text that is not JSON: `JSON.parse` (V8: "Unexpected token ...", "... in JSON at position ...") and serde_json
 * ("Unexpected JSON: ...") word it differently, and so does Bun, which recorded the fixtures ("JSON Parse error: ...").
 * The callers wrap the error in their own text ("The client sent an invalid RPC frame."), so the parity case is that
 * both sides refuse the text; the wording is not compared.
 */
const JSON_SYNTAX = "<JSON syntax error>";
const syntax = (outcome: Outcome): Outcome =>
  "err" in outcome && outcome.err.startsWith("Unexpected JSON: ") ? { err: JSON_SYNTAX } : outcome;

/** The TypeScript answer: a JSON copy of the value (`text` answers stay exact text), or the error message. */
function ts(fn: () => unknown, text = false): Outcome {
  try {
    const out = fn();
    return { ok: text ? out : canonical(JSON.parse(JSON.stringify(out === undefined ? null : out))) };
  } catch (error) {
    if (error instanceof SyntaxError && error.message.includes("JSON")) return { err: JSON_SYNTAX };
    return { err: error instanceof Error ? error.message : String(error) };
  }
}
const rustCanonical = (outcome: Outcome): Outcome => ("ok" in outcome ? { ok: canonical(outcome.ok) } : outcome);

const LONE_SURROGATE = /\p{Cs}/u;
const hasLone = (value: unknown): boolean =>
  typeof value === "string"
    ? LONE_SURROGATE.test(value)
    : Array.isArray(value)
      ? value.some(hasLone)
      : value !== null && typeof value === "object"
        ? Object.entries(value).some(([key, item]) => LONE_SURROGATE.test(key) || hasLone(item))
        : false;

interface Mismatch {
  method: string;
  input: unknown;
  ts: Outcome;
  rust: Outcome;
}

/** Runs `count` generated cases; collects the first few mismatches of each kind (error vs answer, text, ...). */
async function differential(
  method: string,
  count: number,
  seed: number,
  generate: (r: Rng, index: number) => { input: unknown; params: string; ts: () => Outcome } | undefined,
  probe: Probe,
  compare: (rust: Outcome) => Outcome = rustCanonical,
): Promise<Mismatch[]> {
  const r = random(seed);
  const mismatches: Mismatch[] = [];
  const kinds = new Map<string, number>();
  const batch: Promise<void>[] = [];
  for (let index = 0; index < count; index += 1) {
    const made = generate(r, index);
    // serde_json cannot hold a lone surrogate (JavaScript strings can): such text is not a parity case here.
    if (!made || hasLone(JSON.parse(made.params))) continue;
    const expected = made.ts();
    batch.push(
      probe.call(method, made.params).then((answer) => {
        const rust = syntax(compare(answer));
        if (JSON.stringify(rust) === JSON.stringify(expected)) return;
        const kind = `${Object.keys(expected)[0]}/${Object.keys(rust)[0]}:${"err" in expected ? expected.err : ""}|${"err" in rust ? rust.err : ""}`;
        const seen = kinds.get(kind) ?? 0;
        kinds.set(kind, seen + 1);
        if (seen < 2)
          mismatches.push({ method: `${method} #${index} seed ${seed}`, input: made.input, ts: expected, rust });
      }),
    );
  }
  await Promise.all(batch);
  return mismatches;
}

const SUPPORT: Record<string, (value: unknown) => unknown> = {
  v1: decodeTeamProtocolSupportV1,
  providerAware: (value) => decodeTeamProtocolSupportProviderAware(value),
  v9: decodeTeamProtocolSupportV9,
  v10: decodeTeamProtocolSupportV10,
  expanded: decodeTeamProtocolSupportExpanded,
};
const FRAMES: Record<string, (value: unknown) => unknown> = {
  rpc: decodeTeamProtocolV2RpcFrame,
  auth: decodeTeamProtocolV2AuthFrame,
  event: decodeTeamProtocolV2EventFrame,
  file: decodeTeamProtocolV2FileControlFrame,
};

describe.skipIf(!built)("QA Team codecs: random inputs, TypeScript vs Rust", () => {
  let probe: Probe;
  beforeAll(() => {
    probe = new Probe(probeBinary);
  });
  afterAll(() => probe?.stop());

  it("decodes host support (v1, provider-aware, v9, v10, expanded) alike", async () => {
    const seeds = (fixture("support.json") as Array<{ input: unknown }>).map((item) => item.input);
    const found: Mismatch[] = [];
    for (const [index, [version, decode]] of Object.entries(SUPPORT).entries()) {
      found.push(
        ...(await differential(
          "team:support.decode",
          CASES,
          SEED + index,
          (r) => {
            let value = r.pick(seeds);
            for (let step = 1 + r.int(3); step > 0; step -= 1) value = mutate(value, r);
            const text = toText(value, r, true);
            return {
              input: { version, text },
              params: `{"version":${JSON.stringify(version)},"value":${text}}`,
              ts: () => ts(() => decode(JSON.parse(text))),
            };
          },
          probe,
        )),
      );
    }
    expect(found).toEqual([]);
  }, 120_000);

  it("decodes WebRTC frames (rpc, auth, event, file) alike", async () => {
    const cases = fixture("framing-decode.json").cases as Array<{ family: string; mode: string; input: unknown }>;
    const found: Mismatch[] = [];
    for (const [index, [family, decode]] of Object.entries(FRAMES).entries()) {
      const seeds = cases.filter((item) => item.family === family && item.mode === "value").map((item) => item.input);
      found.push(
        ...(await differential(
          "team:frame.decode",
          CASES,
          SEED + 10 + index,
          (r) => {
            let value = r.pick(seeds);
            for (let step = 1 + r.int(3); step > 0; step -= 1) value = mutate(value, r);
            const text = toText(value, r, true);
            return {
              input: { family, text },
              params: `{"family":${JSON.stringify(family)},"text":${JSON.stringify(text)}}`,
              ts: () => ts(() => decode(text)),
            };
          },
          probe,
        )),
      );
    }
    expect(found).toEqual([]);
  }, 120_000);

  it("encodes WebRTC frames alike (exact text)", async () => {
    const seeds = (fixture("framing-encode.json").cases as Array<{ input: unknown }>).map((item) => item.input);
    const found = await differential(
      "team:frame.encode",
      CASES * 2,
      SEED + 20,
      (r) => {
        let value = r.pick(seeds);
        for (let step = r.int(3); step > 0; step -= 1) value = mutate(value, r);
        const text = toText(value, r, true);
        return {
          input: text,
          params: `{"frame":${text}}`,
          ts: () => ts(() => encodeTeamProtocolV2Frame(JSON.parse(text)), true),
        };
      },
      probe,
      (rust) => rust,
    );
    expect(found).toEqual([]);
  }, 120_000);

  it("decodes and encodes WebSocket client events alike", async () => {
    const data = fixture("client-events.json");
    const seeds = [
      ...(data.cases as Array<{ value: unknown }>).map((item) => item.value),
      ...(data.encodes as Array<{ event: unknown }>).map((item) => item.event),
    ];
    const found: Mismatch[] = [];
    // The encoders take an event: TS `JSON.stringify`s whatever it is given (its type admits only events, and every
    // caller passes a decoded or built one), Rust takes the decoded event. So they are compared on what the decoder of
    // the same form gives; the decoders get every value.
    const any = (value: unknown) => ({ value });
    const decoded = (decode: (value: unknown) => unknown) => (value: unknown) => {
      try {
        return { value: JSON.parse(JSON.stringify(decode(value))) as unknown };
      } catch {
        return undefined;
      }
    };
    const runs = [
      [
        "team:clientEvent.decode",
        "wire",
        "value",
        (value: unknown) => decodeTeamProtocolV1ClientEvent(value),
        false,
        any,
      ],
      [
        "team:clientEvent.decode",
        "current",
        "value",
        (value: unknown) => decodeTeamProtocolV1CurrentClientEvent(value),
        false,
        any,
      ],
      [
        "team:clientEvent.encode",
        "wire",
        "event",
        (value: unknown) => encodeTeamProtocolV1ClientEvent(value as never),
        true,
        decoded(decodeTeamProtocolV1ClientEvent),
      ],
      [
        "team:clientEvent.encode",
        "current",
        "event",
        (value: unknown) => encodeTeamProtocolV1CurrentClientEvent(value as never),
        true,
        decoded(decodeTeamProtocolV1CurrentClientEvent),
      ],
    ] as const;
    for (const [index, [method, form, field, run, text, domain]] of runs.entries()) {
      found.push(
        ...(await differential(
          method,
          CASES,
          SEED + 30 + index,
          (r) => {
            let value = r.pick(seeds);
            for (let step = 1 + r.int(3); step > 0; step -= 1) value = mutate(value, r);
            const input = domain(value);
            if (!input) return undefined;
            const json = toText(input.value, r, true);
            return {
              input: { form, json },
              params: `{"form":"${form}","${field}":${json}}`,
              ts: () => ts(() => run(JSON.parse(json)), text),
            };
          },
          probe,
          text ? (rust) => rust : rustCanonical,
        )),
      );
    }
    expect(found).toEqual([]);
  }, 120_000);

  it("reads the protocol and capability headers alike", async () => {
    const protocols = [
      ...["10", "9", "8", "7", "1", "0", "11", " 10 ", "10,9", "9, 10", "1e1", "0x0a", "0b1010", "0o12", "+10", "-0"],
      ...["10.0", "10.5", "", " ", "abc", "Infinity", " 10", "10 ", "﻿10", "᠎10", "\u008510"],
      ...["١٠", "9007199254740993", "1_0", "0x", "1e", "00010", ".5e1", "5.", "10\u0000"],
    ];
    const names = [...TEAM_CURRENT_CAPABILITIES.slice(0, 40), "Bad", "x-y", "future-capability", "a--b", "", " x-y"];
    const list = (r: Rng) =>
      Array.from({ length: r.int(6) }, () => r.pick(names)).join(r.pick([",", ", ", " ,", ",,", "\t,"]));
    const found = await differential(
      "team:capabilities.fromHeaders",
      CASES * 3,
      SEED + 40,
      (r) => {
        const headers: Record<string, string | string[]> = {};
        if (r.chance(0.9))
          headers["codebot-protocol-version"] = r.chance(0.1)
            ? [r.pick(protocols), r.pick(protocols)]
            : r.pick(protocols);
        if (r.chance(0.8)) headers["codebot-capabilities"] = r.chance(0.1) ? [list(r), list(r)] : list(r);
        if (r.chance(0.5)) headers["codebot-absent-capabilities"] = r.chance(0.1) ? [list(r), list(r)] : list(r);
        return {
          input: headers,
          params: JSON.stringify({ headers }),
          ts: () =>
            ts(() => ({
              protocol: requestProtocol({ headers } as any),
              capabilities: [...requestCapabilities({ headers } as any)],
            })),
        };
      },
      probe,
    );
    expect(found).toEqual([]);
  }, 120_000);

  it("reads bearer tokens alike", async () => {
    const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-";
    const found = await differential(
      "team:auth.bearerToken",
      CASES * 3,
      SEED + 50,
      (r) => {
        const length = r.pick([0, 1, 19, 20, 21, 64, 511, 512, 513]);
        let token = Array.from({ length }, () => alphabet[r.int(alphabet.length)]).join("");
        if (r.chance(0.3)) {
          const place = r.int(token.length + 1);
          token = token.slice(0, place) + r.pick(["=", ".", "é", " ", "+", "/", " ", "İ"]) + token.slice(place);
        }
        const header =
          r.pick(["Bearer", "bearer", "BEARER", "Basic", ""]) +
          r.pick([" ", " ", " ", "  ", "\t", " ", ""]) +
          token +
          r.pick(["", "", "", " ", "\n", "\t"]);
        return {
          input: header,
          params: JSON.stringify({ header }),
          ts: () => ts(() => bearerToken(header)),
        };
      },
      probe,
    );
    expect(found).toEqual([]);
  }, 120_000);

  it("negotiates protocols and lists capabilities alike", async () => {
    const found: Mismatch[] = [];
    found.push(
      ...(await differential(
        "team:protocol.negotiate",
        CASES,
        SEED + 60,
        (r) => {
          const range = () => ({ minimum: r.int(13), maximum: r.int(13) });
          const local = range();
          const remote = range();
          return {
            input: { local, remote },
            params: JSON.stringify({ local, remote }),
            ts: () =>
              ts(() => ({
                protocol: highestCommonTeamProtocol(local, remote),
                update: teamProtocolUpdateDirection(local, remote),
              })),
          };
        },
        probe,
      )),
    );
    found.push(
      ...(await differential(
        "team:capabilities.headers",
        CASES,
        SEED + 61,
        (r) => {
          const protocol = r.chance(0.1) ? null : r.int(13);
          const capabilities = Array.from({ length: r.int(30) }, () =>
            r.chance(0.9) ? r.pick(TEAM_CURRENT_CAPABILITIES) : r.pick(["future-capability", "Bad", "x-y"]),
          );
          return {
            input: { protocol, capabilities },
            params: JSON.stringify({ protocol, capabilities }),
            ts: () => ts(() => teamCapabilityHeaders(protocol ?? undefined, capabilities)),
          };
        },
        probe,
      )),
    );
    found.push(
      ...(await differential(
        "team:capabilities.forProtocol",
        40,
        SEED + 62,
        (_r, index) => {
          const protocol = index < 20 ? index - 2 : null;
          return {
            input: protocol,
            params: JSON.stringify({ protocol }),
            ts: () => ts(() => teamCapabilitiesForProtocol(protocol ?? undefined)),
          };
        },
        probe,
      )),
    );
    expect(found).toEqual([]);
  }, 120_000);

  it("encodes and decodes binary file chunks alike", async () => {
    const ids = [
      "t",
      "abc",
      "a-b_c",
      "a".repeat(64),
      "a".repeat(128),
      "a".repeat(129),
      "é",
      "﻿abc",
      " a",
      "a b",
      "\u{1F600}",
    ];
    const hex = (bytes: Uint8Array) => Buffer.from(bytes).toString("base64");
    const found: Mismatch[] = [];
    found.push(
      ...(await differential(
        "team:chunk.encode",
        CASES,
        SEED + 70,
        (r) => {
          const transferId = r.pick(ids);
          const offset = r.pick([0, 1, 255, 2 ** 32, 2 ** 53 - 1, 2 ** 53]);
          const bytes = new Uint8Array(r.pick([0, 1, 10, 1000, 65_000, 65_526, 65_527]));
          for (let index = 0; index < Math.min(bytes.length, 64); index += 1) bytes[index] = r.int(256);
          const limit = r.pick([undefined, 12, 13, 100, 65_536]);
          const params = {
            transferId,
            offset,
            bytesBase64: hex(bytes),
            ...(limit === undefined ? {} : { maximumMessageSize: limit }),
          };
          return {
            input: { ...params, bytesBase64: `${bytes.length} bytes` },
            params: JSON.stringify(params),
            ts: () => ts(() => hex(encodeTeamProtocolV2FileChunk({ transferId, offset, bytes }, limit)), true),
          };
        },
        probe,
        (rust) => rust,
      )),
    );
    found.push(
      ...(await differential(
        "team:chunk.decode",
        CASES * 2,
        SEED + 71,
        (r) => {
          const id = new TextEncoder().encode(r.pick(ids));
          const frame = new Uint8Array(10 + id.length + r.pick([0, 1, 5]));
          frame[0] = 2;
          frame[1] = id.length;
          frame.set(id, 2);
          new DataView(frame.buffer).setBigUint64(2 + id.length, BigInt(r.pick([0, 1, 2 ** 53 - 1, 2 ** 53, 2 ** 60])));
          let bytes = frame;
          switch (r.int(6)) {
            case 0:
              bytes = frame.slice(0, r.int(frame.length + 1));
              break;
            case 1:
              bytes[r.int(bytes.length)] = r.int(256);
              break;
            case 2:
              bytes[1] = r.int(256);
              break;
            case 3: {
              // A byte order mark in front of the transfer id.
              const withMark = new Uint8Array(frame.length + 3);
              withMark.set(frame.subarray(0, 2));
              withMark[1] = id.length + 3;
              withMark.set([0xef, 0xbb, 0xbf], 2);
              withMark.set(frame.subarray(2), 5);
              bytes = withMark;
              break;
            }
            default:
              break;
          }
          return {
            input: Buffer.from(bytes).toString("hex"),
            params: JSON.stringify({ frameBase64: hex(bytes) }),
            ts: () =>
              ts(() => {
                const chunk = decodeTeamProtocolV2FileChunk(bytes);
                return { transferId: chunk.transferId, offset: chunk.offset, bytesBase64: hex(chunk.bytes) };
              }),
          };
        },
        probe,
      )),
    );
    expect(found).toEqual([]);
  }, 120_000);
});
