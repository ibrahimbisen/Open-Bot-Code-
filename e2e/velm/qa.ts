import { execFile } from "node:child_process";

export type Result = { name: string; ok: boolean; detail: unknown };
export const results: Result[] = [];
export const log = (message: string) => process.stdout.write(`${new Date().toISOString().slice(11, 19)} ${message}\n`);
export const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));
export const text = (error: unknown) => (error instanceof Error ? error.message : String(error));

export async function check(name: string, run: () => Promise<unknown>): Promise<boolean> {
  try {
    const detail = await run();
    results.push({ name, ok: true, detail: detail ?? null });
    log(`PASS ${name}${detail === undefined ? "" : ` ${JSON.stringify(detail).slice(0, 400)}`}`);
    return true;
  } catch (error) {
    results.push({ name, ok: false, detail: text(error) });
    log(`FAIL ${name}: ${text(error).slice(0, 600)}`);
    return false;
  }
}

export async function waitFor<T>(
  label: string,
  read: () => Promise<T>,
  ok: (value: T) => boolean,
  timeoutMs = 30_000,
): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  let last: T | undefined;
  let lastError: unknown = null;
  for (;;) {
    try {
      last = await read();
      if (ok(last)) return last;
    } catch (error) {
      lastError = error;
    }
    if (Date.now() > deadline) {
      throw new Error(
        `${label}: not reached in ${timeoutMs} ms; last ${JSON.stringify(last)} ${lastError ? text(lastError) : ""}`,
      );
    }
    await sleep(200);
  }
}

export function topMemory(): Promise<Map<number, number>> {
  return new Promise((done) => {
    execFile(
      "top",
      ["-l", "1", "-stats", "pid,mem", "-n", "2000"],
      { timeout: 60_000, maxBuffer: 16 << 20 },
      (_error, stdout) => {
        const memory = new Map<number, number>();
        const units: Record<string, number> = { B: 1, K: 1024, M: 1048576, G: 1073741824 };
        for (const line of String(stdout ?? "").split("\n")) {
          const match = /^\s*(\d+)\s+([\d.]+)([BKMG])/u.exec(line);
          if (match?.[1] && match[2] && match[3])
            memory.set(Number(match[1]), Number(match[2]) * (units[match[3]] ?? 1));
        }
        done(memory);
      },
    );
  });
}

export function numbersOf(json: string): number[] {
  const parsed = JSON.parse(json);
  return Array.isArray(parsed) ? parsed.filter((entry): entry is number => typeof entry === "number") : [];
}

export interface Preferences {
  snapToGrid: boolean | null;
  alignObjects: boolean | null;
  linkPreviews: boolean | null;
  revision: string | null;
}

function flagOf(value: boolean | undefined): boolean | null {
  return typeof value === "boolean" ? value : null;
}

export function preferencesOf(json: string): Preferences {
  const parsed = JSON.parse(json);
  return {
    snapToGrid: flagOf(parsed?.snap_to_grid),
    alignObjects: flagOf(parsed?.align_objects),
    linkPreviews: flagOf(parsed?.link_previews),
    revision: typeof parsed?.revision === "string" ? parsed.revision : null,
  };
}
