// biome-ignore-all lint: recorder script, run by hand with bun.
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Effect, Schema } from "effect";
import { sourceText } from "../../../../packages/i18n/src/source-text";
import { errorReference } from "../../../../packages/user-errors/src/reference";
import { runCauseEffect } from "../../../../src/backend/effect-boundary";
import { EncryptedRecordStore } from "../../../../src/main/password-managers/encrypted-record-store";
import { PasswordManagersService } from "../../../../src/main/password-managers/password-managers-service";
import {
  type ProtonPassCliRunner,
  ProtonPassDriver,
  protonPassRecordSchema,
} from "../../../../src/main/password-managers/proton-pass-driver";
import { type Answer, CASES, type Step } from "./proton-cases";

const NOW = 1_700_000_000_000;
const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));

const cipher = {
  canPersist: () => true,
  encrypt: (value: string) => Buffer.concat([Buffer.from("enc:"), Buffer.from(value, "utf8").reverse()]),
  decrypt: (value: Buffer) => {
    if (!value.subarray(0, 4).equals(Buffer.from("enc:"))) throw new Error("Cannot decrypt.");
    return Buffer.from(value.subarray(4)).reverse().toString("utf8");
  },
};

async function outcome(run: () => unknown): Promise<Record<string, unknown>> {
  try {
    const result = await run();
    return { result: result === undefined ? null : result };
  } catch (error) {
    return { error: error instanceof Error ? error.message : String(error), reference: errorReference(error) };
  }
}

function commandKey(args: readonly string[]): string {
  return args.map((arg) => (arg.startsWith("CodeBot ") ? "$agent" : arg)).join(" ");
}

function normalizer(folder: string) {
  const keys: string[] = [];
  return (value: unknown): unknown => {
    const text = JSON.stringify(value ?? null)
      .split(folder)
      .join("$data")
      .replace(/sign-in-[0-9a-f]{12}/gu, "sign-in-$hex")
      .replace(/(CodeBot [^"]*) [0-9a-f]{6}"/gu, '$1 $hex"')
      .replace(/[0-9a-f]{64}/gu, (key) => {
        if (!keys.includes(key)) keys.push(key);
        return `$key${keys.indexOf(key)}`;
      });
    return JSON.parse(text);
  };
}

const records: unknown[] = [];
for (const testCase of CASES) {
  const folder = mkdtempSync(join(tmpdir(), "proton-record-"));
  const path = join(folder, "codebot-protonpass-connector-v1.json");
  if (typeof testCase.file === "string") writeFileSync(path, testCase.file);
  else if (testCase.file !== undefined)
    writeFileSync(
      path,
      `${JSON.stringify({ version: 1, record: cipher.encrypt(JSON.stringify(testCase.file)).toString("base64") })}\n`,
    );
  const dataDirectory = join(folder, "provider-state", "protonpass-host");
  const script = new Map<string, Answer[]>(Object.entries(testCase.script).map(([key, list]) => [key, [...list]]));
  const held = new Map<string, () => void>();
  let calls: unknown[] = [];
  let installs = 0;
  let lastActivity = Date.now();
  let inflight = 0;
  const runCli: ProtonPassCliRunner = (executable, args, options) => {
    lastActivity = Date.now();
    inflight += 1;
    let counted = true;
    const uncount = () => {
      lastActivity = Date.now();
      if (!counted) return;
      counted = false;
      inflight -= 1;
    };
    const key = commandKey(args);
    calls.push({ executable, args: [...args], env: options.env, timeoutMs: options.timeoutMs });
    const answer = script.get(key)?.shift() ?? { code: 1, stderr: "unscripted" };
    return new Promise((done, fail) => {
      const failed = () => {
        uncount();
        fail(new Error(sourceText("error.connector.protonPassFailed")));
      };
      if (options.signal.aborted) return failed();
      const finish = () => {
        uncount();
        done({ code: answer.code, stdout: answer.stdout ?? "", stderr: answer.stderr ?? "" });
      };
      options.signal.addEventListener("abort", () => {
        held.delete(key);
        failed();
      });
      setTimeout(() => {
        for (const chunk of answer.chunks ?? []) options.onOutput?.(chunk);
        if (answer.hold) {
          uncount();
          held.set(key, finish);
        } else finish();
      }, 0);
    });
  };
  const driver = new ProtonPassDriver({
    store: new EncryptedRecordStore({
      path,
      cipher,
      decode: Schema.decodeUnknownSync(protonPassRecordSchema),
      unreadable: sourceText("error.connector.protonPassFileUnreadable"),
    }),
    dataDirectory,
    hostName: "test-host",
    installCli:
      testCase.installer === false
        ? null
        : () =>
            Effect.sync(() => {
              installs += 1;
              return "/fake/pass-cli";
            }),
    runCli,
    now: () => NOW,
  });
  const service = new PasswordManagersService([driver]);
  const events: unknown[] = [];
  service.onChanged((status) => {
    lastActivity = Date.now();
    events.push(status);
  });
  const normalize = normalizer(folder);
  const results: unknown[] = [];
  for (const step of testCase.steps as Step[]) {
    events.length = 0;
    calls = [];
    installs = 0;
    let answer: Record<string, unknown>;
    switch (step.op) {
      case "load":
        answer = await outcome(() => runCauseEffect(service.load()));
        break;
      case "list":
        answer = await outcome(() => service.list());
        break;
      case "connect":
        answer = await outcome(() => runCauseEffect(service.connect(step.input as never)));
        break;
      case "cancel":
        answer = await outcome(() => runCauseEffect(service.cancel(step.manager as never)));
        break;
      case "disconnect":
        answer = await outcome(() => runCauseEffect(service.disconnect(step.manager as never)));
        break;
      case "signInPage":
        answer = await outcome(() => service.signInPage(step.manager as never));
        break;
      case "release": {
        const finish = held.get(step.key);
        held.delete(step.key);
        finish?.();
        answer = { result: finish !== undefined };
        break;
      }
      case "file": {
        const text = existsSync(path) ? readFileSync(path, "utf8") : null;
        if (text === null) answer = { result: null };
        else {
          const envelope = JSON.parse(text);
          answer = {
            result: {
              keys: Object.keys(envelope),
              endsWithNewline: text.endsWith("}\n"),
              record: JSON.parse(cipher.decrypt(Buffer.from(envelope.record, "base64"))),
            },
          };
        }
        break;
      }
      case "dataExists":
        answer = { result: existsSync(dataDirectory) };
        break;
    }
    lastActivity = Date.now();
    const started = Date.now();
    const busy = () => inflight > 0 || (service.list()[0]?.state === "signing-in" && held.size === 0);
    while ((busy() || Date.now() - lastActivity < 300) && Date.now() - started < 10_000) await sleep(20);
    results.push(normalize({ ...answer, events: [...events], calls, installs }));
  }
  await runCauseEffect(service.dispose());
  records.push({ name: testCase.name, file: testCase.file ?? null, installer: testCase.installer !== false, script: testCase.script, steps: testCase.steps, expected: results });
  rmSync(folder, { recursive: true, force: true });
}

const out = resolve(import.meta.dir, "../fixtures/proton.cases.json");
writeFileSync(out, `${JSON.stringify({ now: NOW, cases: records }, null, 2)}\n`);
console.log(`wrote ${records.length} cases to ${out}`);
