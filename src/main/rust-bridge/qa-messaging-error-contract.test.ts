// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: test doubles and parsed fixtures: the stubs hold only the members the test reads.
// biome-ignore-all lint/plugin: test doubles carry generic JSON payloads.
// QA-MSG: the TypeScript half of the adapter error contract (see qa-messaging-error-contract.json). The Rust half,
// crates/messaging/tests/qa_error_contract.rs, checks that codebot_messaging::host sends exactly this data.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  DiscordApiError,
  MessagingConnectionError,
  TelegramCallError,
  WhatsAppAnswerPartlySent,
  WhatsAppRefusedError,
} from "../../backend/messaging/messaging-types";
import { SlackApiError } from "../../backend/messaging/slack/slack-web-api";
import { RustBridgeRpcError } from "./client";
import { ADAPTER_FAILED, adapterCause, DIRECT_FAILED } from "./messaging-proxy";

interface Expected {
  class: string;
  fields: Record<string, unknown>;
  cause?: Expected;
}

interface Case {
  message: string;
  data: Record<string, unknown>;
  ts: Expected;
}

const fixture = JSON.parse(readFileSync(join(__dirname, "qa-messaging-error-contract.json"), "utf8")) as {
  cases: Case[];
};

const CLASSES: Record<string, unknown> = {
  TelegramCallError,
  DiscordApiError,
  SlackApiError,
  MessagingConnectionError,
  WhatsAppRefusedError,
  WhatsAppAnswerPartlySent,
  Error,
};

function check(actual: unknown, expected: Expected) {
  const expectedClass = CLASSES[expected.class] as new (...args: never[]) => unknown;
  expect(actual).toBeInstanceOf(expectedClass);
  if (expected.class === "Error") expect((actual as Error).constructor).toBe(Error);
  const fields = actual as Record<string, unknown>;
  for (const [key, value] of Object.entries(expected.fields)) {
    // the TypeScript classes keep a missing Discord wait as undefined
    if (key === "retryAfterMs" && value === null) expect(fields[key] ?? null).toBeNull();
    else expect(fields[key], `${expected.class}.${key}`).toEqual(value);
  }
  if (expected.cause) check((actual as Error).cause, expected.cause);
}

describe("QA-MSG adapter error contract (Rust host -> adapterCause)", () => {
  it("has the cases", () => {
    expect(fixture.cases.length).toBeGreaterThanOrEqual(10);
  });

  for (const testCase of fixture.cases) {
    it(`maps ${JSON.stringify(testCase.data)} to ${testCase.ts.class}`, () => {
      const cause = adapterCause(new RustBridgeRpcError(ADAPTER_FAILED, testCase.message, testCase.data));
      check(cause, testCase.ts);
    });
  }

  it("maps the direct-mode token states and leaves other errors as they are", () => {
    const invalid = adapterCause(new RustBridgeRpcError(DIRECT_FAILED, "refused", { code: "invalid_token" }));
    expect(invalid).toBeInstanceOf(MessagingConnectionError);
    expect((invalid as MessagingConnectionError).state).toBe("invalid_token");
    const other = adapterCause(
      new RustBridgeRpcError(DIRECT_FAILED, "Slack could not be reached.", { code: "unreachable" }),
    );
    expect(other).toBeInstanceOf(Error);
    expect((other as Error).message).toBe("Slack could not be reached.");
    const plain = new Error("not from the bridge");
    expect(adapterCause(plain)).toBe(plain);
  });
});
