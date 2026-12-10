import type { EgressProxy } from "../mocks/egress-proxy";
import type { TelegramMock } from "../mocks/telegram";
import type { WebMock } from "../mocks/web";
import type { ProviderFakes } from "./environment";
import type { FlagProfile } from "./flags";
import type { ProcessInfo } from "./processes";

export type Json = string | number | boolean | null | Json[] | { [key: string]: Json };
export type Evidence = { [key: string]: Json };

export function toJson<T>(value: T): Json {
  return JSON.parse(JSON.stringify(value) ?? "null");
}

export type ScenarioStatus = "pass" | "fail" | "skip" | "blocked";
export type ScenarioPhase = "first" | "restart" | "crash";
export type Outcome = Record<string, Json>;

export interface ScenarioResult {
  id: string;
  phase: ScenarioPhase;
  status: ScenarioStatus;
  ms: number;
  outcome: Outcome;
  expected?: Outcome;
  detail?: string;
  evidence?: Evidence;
}

export interface PageLike {
  evaluate<R, A>(fn: (arg: A) => R | Promise<R>, arg: A): Promise<R>;
}

export interface AppHandle {
  readonly pid: number;
  readonly pageErrors: string[];
  readonly options: { readonly profileDir: string };
  tree(): ProcessInfo[];
  evaluateMain(expression: string): Promise<unknown>;
}

export interface ScenarioContext {
  app: AppHandle;
  page: PageLike;
  profile: FlagProfile;
  env: NodeJS.ProcessEnv;
  mocks: { web: WebMock; telegram: TelegramMock; egress: EgressProxy };
  codexLog: string;
  providers: ProviderFakes;
  workspace: string;
  state: Map<string, string>;
  note(message: string): void;
}

export interface ScenarioReturn {
  outcome: Outcome;
  expected?: Outcome;
  evidence?: Evidence;
}

export interface Scenario {
  id: string;
  phase: ScenarioPhase;
  title: string;
  run(context: ScenarioContext): Promise<ScenarioReturn>;
}

export class Blocked extends Error {
  constructor(
    message: string,
    readonly evidence: Evidence = {},
  ) {
    super(message);
  }
}

export class Skipped extends Error {}

export const NOT_IMPLEMENTED_IN_SHELL = /channel not implemented in the Rust shell: ([^\s'"]+)/u;

export class NotReady extends Blocked {
  constructor(readonly channel: string) {
    super(`The Tauri shell does not answer ${channel} yet.`, { notReady: [channel] });
  }
}

export async function until<T>(
  label: string,
  read: () => Promise<T>,
  ready: (value: T) => boolean,
  timeoutMs = 60_000,
  intervalMs = 250,
): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  let lastText = "nothing yet";
  for (;;) {
    let attempt: { ok: true; value: T } | { ok: false; error: unknown };
    try {
      attempt = { ok: true, value: await read() };
    } catch (error) {
      attempt = { ok: false, error };
    }
    if (attempt.ok) {
      if (ready(attempt.value)) return attempt.value;
      lastText = JSON.stringify(attempt.value)?.slice(0, 600) ?? "undefined";
    } else lastText = errorText(attempt.error);
    if (Date.now() > deadline) throw new Error(`Timed out after ${timeoutMs} ms: ${label}. Last: ${lastText}`);
    await new Promise((done) => setTimeout(done, intervalMs));
  }
}

export function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
