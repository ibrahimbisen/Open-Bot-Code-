// biome-ignore-all lint: recorder script, run by hand with bun.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { errorReference } from "../../../../packages/user-errors/src/reference";
import { runCauseEffect } from "../../../../src/backend/effect-boundary";
import { stringPayload } from "../../../../src/main/ipc/validation";
import { decodeVaultSaveInput, decodeVaultSecretRequest } from "../../../../src/main/vault-inputs";
import { VaultService } from "../../../../src/main/vault-service";
import { VaultStore } from "../../../../src/main/vault-store";
import { CASES, type Step } from "./vault-cases";

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/gu;

function fakeCipher(state: { persist: boolean }) {
  return {
    canPersist: () => state.persist,
    encrypt: (value: string) => Buffer.concat([Buffer.from("enc:"), Buffer.from(value, "utf8").reverse()]),
    decrypt: (value: Buffer) => {
      if (!value.subarray(0, 4).equals(Buffer.from("enc:"))) throw new Error("Cannot decrypt.");
      return Buffer.from(value.subarray(4)).reverse().toString("utf8");
    },
  };
}

async function outcome(run: () => unknown): Promise<Record<string, unknown>> {
  try {
    const result = await run();
    return { result: result === undefined ? null : result };
  } catch (error) {
    return { error: error instanceof Error ? error.message : String(error), reference: errorReference(error) };
  }
}

function substitute(value: unknown, ids: string[]): unknown {
  if (typeof value === "string") return value.replace(/\$id(\d+)/gu, (_, index: string) => ids[Number(index)] ?? "missing-id");
  if (Array.isArray(value)) return value.map((item) => substitute(item, ids));
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, substitute(item, ids)]));
  return value;
}

function normalize(value: unknown, ids: string[]): unknown {
  const text = JSON.stringify(value ?? null).replace(UUID, (id) => {
    if (!ids.includes(id)) ids.push(id);
    return `$id${ids.indexOf(id)}`;
  });
  return JSON.parse(text);
}

const records: unknown[] = [];
for (const testCase of CASES) {
  const folder = mkdtempSync(join(tmpdir(), "vault-record-"));
  const path = join(folder, "codebot-vault-v1.json");
  if (testCase.file !== undefined) writeFileSync(path, testCase.file);
  const cipherState = { persist: testCase.persist ?? true };
  const cipher = fakeCipher(cipherState);
  const vault = new VaultService({ store: new VaultStore(path, cipher), canPersist: cipher.canPersist });
  const events: unknown[] = [];
  vault.onChanged((state) => events.push(state));
  const ids: string[] = [];
  const results: unknown[] = [];
  const realNow = Date.now;
  for (const step of testCase.steps as Step[]) {
    events.length = 0;
    const input = substitute(step.input, ids);
    let answer: Record<string, unknown>;
    switch (step.op) {
      case "load":
        answer = await outcome(() => runCauseEffect(vault.load()));
        break;
      case "list":
        answer = await outcome(() => runCauseEffect(vault.reload()));
        break;
      case "save":
        answer = await outcome(() => runCauseEffect(vault.save(decodeVaultSaveInput(input))));
        break;
      case "delete":
        answer = await outcome(() => runCauseEffect(vault.delete(stringPayload("id", 64)(input))));
        break;
      case "reveal":
        answer = await outcome(() => vault.reveal(decodeVaultSecretRequest(input)));
        break;
      case "import":
        answer = await outcome(() => runCauseEffect(vault.importCsv(String(input))));
        break;
      case "importBig": {
        const { rows, notes } = input as { rows: number; notes: number };
        const lines = ["url,password,notes"];
        for (let row = 0; row < rows; row += 1) lines.push(`site${row}.test,pw${row},${"n".repeat(notes)}`);
        answer = await outcome(() => runCauseEffect(vault.importCsv(`${lines.join("\n")}\n`)));
        break;
      }
      case "reset":
        answer = await outcome(() => runCauseEffect(vault.reset()));
        break;
      case "codes":
        Date.now = () => Number(input);
        answer = await outcome(() => runCauseEffect(vault.codes()));
        Date.now = realNow;
        break;
      case "persist":
        cipherState.persist = Boolean(input);
        answer = { result: null };
        break;
      case "write":
        writeFileSync(path, String(input));
        answer = { result: null };
        break;
      case "file": {
        let text: string | null = null;
        try {
          text = readFileSync(path, "utf8");
        } catch {
          text = null;
        }
        if (text === null) answer = { result: null };
        else {
          const envelope = JSON.parse(text);
          answer = {
            result: {
              keys: Object.keys(envelope),
              version: envelope.version,
              endsWithNewline: text.endsWith("}\n"),
              record: JSON.parse(cipher.decrypt(Buffer.from(envelope.record, "base64"))),
            },
          };
        }
        break;
      }
    }
    results.push(normalize({ ...answer, events: [...events] }, ids));
  }
  records.push({ name: testCase.name, file: testCase.file, persist: testCase.persist ?? true, steps: testCase.steps, expected: results });
  rmSync(folder, { recursive: true, force: true });
}

const out = resolve(import.meta.dir, "../fixtures/vault.cases.json");
writeFileSync(out, `${JSON.stringify({ cases: records }, null, 2)}\n`);
console.log(`wrote ${records.length} cases to ${out}`);
