export interface MockHandover<O, M> {
  readonly first: M;
  readonly next: (options?: O) => M;
}

export function handOverFirst<O, M>(make: (options?: O) => M): MockHandover<O, M> {
  const first = make();
  let kept: M | null = first;
  return {
    first,
    next: (options) => {
      if (kept === null || options !== undefined) return make(options);
      const mock = kept;
      kept = null;
      return mock;
    },
  };
}
