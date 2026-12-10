import { Effect } from "effect";

interface Held {
  readonly run: () => void;
  readonly runsOnClear: boolean;
}

export class TurnEventGate {
  readonly #waits = new Set<symbol>();
  #held: Held[] | null = null;
  #cleared = 0;

  hold(run: () => void): boolean {
    return this.#hold({ run, runsOnClear: false });
  }

  afterHeld(run: () => void): void {
    if (!this.#hold({ run: () => this.afterHeld(run), runsOnClear: true })) run();
  }

  readonly settled: Effect.Effect<void> = Effect.suspend(() =>
    this.#held === null
      ? Effect.void
      : Effect.callback<void>((resume) => {
          let waiting = true;
          this.afterHeld(() => {
            if (waiting) resume(Effect.void);
          });
          return Effect.sync(() => {
            waiting = false;
          });
        }),
  );

  around<A, E, R>(effect: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> {
    return Effect.suspend(() => {
      const wait = this.#open();
      return effect.pipe(Effect.onExit(() => Effect.sync(() => this.#close(wait))));
    });
  }

  clear(): void {
    const held = this.#held ?? [];
    this.#cleared += 1;
    this.#waits.clear();
    this.#held = null;
    for (const entry of held) if (entry.runsOnClear) entry.run();
  }

  #hold(entry: Held): boolean {
    if (this.#held === null) return false;
    this.#held.push(entry);
    return true;
  }

  #open(): symbol {
    const wait = Symbol("rust wait");
    this.#waits.add(wait);
    this.#held ??= [];
    return wait;
  }

  #close(wait: symbol): void {
    if (!this.#waits.delete(wait) || this.#waits.size > 0) return;
    const held = this.#held ?? [];
    const cleared = this.#cleared;
    this.#held = null;
    if (held.length > 0)
      queueMicrotask(() => {
        for (const entry of held) if (entry.runsOnClear || this.#cleared === cleared) entry.run();
      });
  }
}
