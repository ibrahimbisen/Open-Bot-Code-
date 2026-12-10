// biome-ignore-all lint: a recording tool for the Rust tests.
// biome-ignore-all plugin: same.
// Writes crates/instance-transfer/tests/fixtures/transfer-server-preferences.json: what `readServerPreferences` and
// `applyServerPreferences` of instance-transfer-server-preferences.ts do with a port that remembers its calls.
// Run from the repository: node node_modules/.bin/tsx crates/instance-transfer/tools/transfer3-fixtures.ts
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { Effect } from "effect";
import { applyServerPreferences, readServerPreferences } from "../../../src/main/instance-transfer-server-preferences";

const KEYS = [
  "timezone",
  "personality",
  "busyMessageMode",
  "agentDefaults",
  "memoryLimit",
  "memoryReview",
  "skillLearning",
  "promptCacheTtl",
  "ownerNotificationLevel",
  "browsingMemory",
  "claudeUserSetup",
  "cacheExpiryCompaction",
  "claudeCompactWindow",
  "machineAlerts",
  "modelVisibility",
  "turnLimits",
];

function port(values: Record<string, unknown>, calls: string[]) {
  return Object.fromEntries(
    KEYS.map((key) => [
      key,
      {
        get: () =>
          key === "machineAlerts" ? { enabled: true, responsibleMemberId: "member-7" } : (values[key] ?? `v-${key}`),
        set: (value: unknown) => {
          calls.push(key);
          return Effect.succeed(value);
        },
      },
    ]),
  ) as never;
}

const reads = [true, false].map((owner) => ({ owner, out: readServerPreferences(port({}, []), owner) }));
const applies: unknown[] = [];
const cases: { name: string; owner: boolean; file: Record<string, unknown> }[] = [
  {
    name: "valid values in file order",
    owner: true,
    file: {
      timezone: "Europe/Berlin",
      personality: "friendly",
      turnLimits: { maxTurns: 5 },
      ownerNotificationLevel: "all",
      skillLearning: { mode: "off" },
      unknown: 1,
    },
  },
  {
    name: "member skips the owner level",
    owner: false,
    file: { ownerNotificationLevel: "all", promptCacheTtl: "5m", claudeUserSetup: true },
  },
  {
    name: "invalid values are counted",
    owner: true,
    file: {
      timezone: 5,
      skillLearning: { mode: "nope" },
      claudeUserSetup: "yes",
      cacheExpiryCompaction: false,
      claudeCompactWindow: 7,
      modelVisibility: "x",
    },
  },
];
for (const entry of cases) {
  const calls: string[] = [];
  const warnings: string[] = [];
  const target = port({}, calls) as Record<string, { set: (value: unknown) => unknown }>;
  // The real parsers sit in `savers`; the port only records what they accepted.
  Effect.runSync(applyServerPreferences(target as never, entry.file as never, entry.owner, warnings) as never);
  applies.push({ ...entry, accepted: calls, warnings });
}
writeFileSync(
  join("crates/instance-transfer/tests/fixtures/transfer-server-preferences.json"),
  `${JSON.stringify({ keys: KEYS, reads, applies }, null, 1)}\n`,
);
