// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records the TS behavior of the CLIENT channel parsers and the provider detection settings store for the Rust
// parity tests of `crates/core/src/channels/{provider_detection,slash_commands}.rs`.
// Run: bun crates/providers/tests/ts/record-client-channels.ts (from the repo root).
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import {
  isResumableSessionList,
  isSlashCommandList,
  parseResumeSessionInput,
  parseSlashCommandChatInput,
} from "../../../../packages/contracts/src/ipc-slash-commands";
import { parseProviderDetectionSettings } from "../../../../src/main/ipc/provider-detection-inputs";
import { ProviderDetectionSettingsStore } from "../../../../src/main/provider-detection-settings-store";

function outcome(run: () => unknown): { ok: unknown } | { error: string } {
  try {
    return { ok: run() ?? null };
  } catch (error) {
    return { error: (error as Error).message };
  }
}

const long = "x".repeat(2049);
const many = Array.from({ length: 17 }, (_, i) => `/f${i}`);
const detectionInputs: unknown[] = [
  null,
  [],
  { enabled: "yes", addresses: [], folders: [], hiddenIds: [] },
  { enabled: true, addresses: [], folders: [], hiddenIds: [] },
  {
    enabled: false,
    addresses: [" http://127.0.0.1:11434/v1 ", "", "http://127.0.0.1:11434/v1"],
    folders: ["~"],
    hiddenIds: [],
  },
  { enabled: true, addresses: ["ftp://x"], folders: [], hiddenIds: [] },
  { enabled: true, addresses: ["http://u:p@host"], folders: [], hiddenIds: [] },
  { enabled: true, addresses: ["http://u@host"], folders: [], hiddenIds: [] },
  { enabled: true, addresses: ["not a url"], folders: [], hiddenIds: [] },
  { enabled: true, addresses: ["https://example.com:8443/v1/"], folders: [], hiddenIds: [] },
  { enabled: true, addresses: [], folders: ["C:\\Tools", "c:/x", "relative", "~/a"], hiddenIds: [] },
  { enabled: true, addresses: [], folders: ["C:\\Tools", "c:/x", "~/a", "/abs"], hiddenIds: [] },
  { enabled: true, addresses: [], folders: ["/a\u0000b"], hiddenIds: [] },
  { enabled: true, addresses: [], folders: many, hiddenIds: [] },
  { enabled: true, addresses: [], folders: [...many.slice(0, 16), "/f0", " /f1 "], hiddenIds: [] },
  { enabled: true, addresses: [], folders: [], hiddenIds: ["models:x", "agent:y", "other:z"] },
  { enabled: true, addresses: [], folders: [], hiddenIds: ["models:x", " agent:y "] },
  { enabled: true, addresses: [], folders: [long], hiddenIds: [] },
  { enabled: true, addresses: [], folders: [3], hiddenIds: [] },
  { enabled: true, addresses: "x", folders: [], hiddenIds: [] },
  { enabled: true, addresses: [], folders: [] },
  { enabled: true, addresses: [], folders: [], hiddenIds: [], extra: 1 },
];

const chatInputs: unknown[] = [
  null,
  { agentId: "a" },
  { agentId: "a", taskId: "t" },
  { agentId: "a", taskId: undefined },
  { agentId: "" },
  { agentId: "a", other: 1 },
  { agentId: "a", taskId: 3 },
  { agentId: "x".repeat(129) },
];
const resumeInputs: unknown[] = [
  null,
  { agentId: "a", sessionId: "s" },
  { agentId: "a" },
  { agentId: "a", sessionId: "s", x: 1 },
  { agentId: "a", sessionId: "" },
];
const entry = {
  name: "x",
  description: "",
  argumentHint: "",
  aliases: [],
  source: "builtin",
  plugin: null,
  kind: "command",
  terminalOnly: false,
  screen: null,
};
const list = {
  agentId: "a",
  taskId: null,
  provider: "claude",
  origin: "session",
  engineVersion: null,
  commands: [entry],
};
const lists: unknown[] = [
  list,
  { ...list, provider: "my-agent" },
  { ...list, provider: "Bad" },
  { ...list, origin: "other" },
  { ...list, taskId: "t", engineVersion: "1.0" },
  { ...list, commands: [{ ...entry, name: "" }] },
  { ...list, commands: [{ ...entry, aliases: [""] }] },
  { ...list, commands: [{ ...entry, screen: "model", source: "mcp", kind: "skill", plugin: "p" }] },
  { ...list, commands: [{ ...entry, screen: "other" }] },
  { ...list, commands: [{ ...entry, terminalOnly: 1 }] },
  { ...list, engineVersion: "v".repeat(81) },
  null,
];
const session = {
  sessionId: "s",
  title: "t",
  firstPrompt: null,
  updatedAt: "2026-01-01",
  createdAt: null,
  gitBranch: null,
  taskId: null,
  current: false,
};
const sessionLists: unknown[] = [
  { agentId: "a", folder: "/f", sessions: [session] },
  { agentId: "a", folder: "/f", sessions: [{ ...session, current: "no" }] },
  { agentId: "a", folder: "/f", sessions: [{ ...session, title: "t".repeat(401) }] },
  { agentId: "a", folder: "/f", sessions: [{ ...session, taskId: "t", gitBranch: "main", createdAt: "x" }] },
  { agentId: "a", sessions: [] },
];

const folder = mkdtempSync(join(tmpdir(), "client-channels-"));
const files: { name: string; text: string | null }[] = [
  { name: "missing", text: null },
  {
    name: "ok",
    text: JSON.stringify({
      version: 1,
      settings: { enabled: false, addresses: ["http://a"], folders: [], hiddenIds: [], x: 1 },
    }),
  },
  { name: "bad-json", text: "{" },
  {
    name: "newer",
    text: JSON.stringify({ version: 2, settings: { enabled: true, addresses: [], folders: [], hiddenIds: [] } }),
  },
  { name: "bad-shape", text: JSON.stringify({ version: 1, settings: { enabled: true } }) },
];
const loads = [];
for (const file of files) {
  const path = join(folder, `${file.name}.json`);
  if (file.text !== null) writeFileSync(path, file.text);
  const store = new ProviderDetectionSettingsStore(path);
  await Effect.runPromise(store.load());
  const set = await Effect.runPromise(
    Effect.result(store.set({ enabled: true, addresses: [], folders: ["/z"], hiddenIds: [] })),
  );
  loads.push({
    text: file.text,
    settings: file.text === null ? null : undefined,
    readOnly: set._tag === "Failure",
    setError: set._tag === "Failure" ? String((set.failure as { cause?: Error }).cause?.message) : null,
  });
  // `get()` before the set: read again from a fresh store.
  const fresh = new ProviderDetectionSettingsStore(path);
  if (file.text !== null) writeFileSync(path, file.text);
  else rmSync(path, { force: true });
  await Effect.runPromise(fresh.load());
  loads[loads.length - 1]!.settings = fresh.get();
}
rmSync(folder, { recursive: true, force: true });

const cases = {
  detection: detectionInputs.map((input) => ({ input, ...outcome(() => parseProviderDetectionSettings(input)) })),
  chat: chatInputs.map((input) => ({ input: input ?? null, ...outcome(() => parseSlashCommandChatInput(input)) })),
  resume: resumeInputs.map((input) => ({ input, ...outcome(() => parseResumeSessionInput(input)) })),
  lists: lists.map((value) => ({ value, valid: isSlashCommandList(value) })),
  sessionLists: sessionLists.map((value) => ({ value, valid: isResumableSessionList(value) })),
  loads,
};
const out = new URL("../../../core/tests/fixtures/client-channels.cases.json", import.meta.url);
await Bun.write(out, `${JSON.stringify(cases, null, 2)}\n`);
console.log("wrote", out.pathname);
