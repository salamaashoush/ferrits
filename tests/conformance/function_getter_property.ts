// A getter defined on a function with `Object.defineProperty`: a read of the
// name calls it, through the type the definition answered, through an
// interface that declares the member plainly, and beside a function that
// holds the same name as a plain property.
interface Limiter {
  <T>(task: () => T): T;
  readonly limit: number;
}

function adaptive(start: number): Limiter {
  let limit = start;
  const run = <T>(task: () => T): T => {
    limit += 1;
    return task();
  };
  return Object.defineProperty(run, "limit", { get: () => limit }) as Limiter;
}

function fixed(limit: number): Limiter {
  const run = <T>(task: () => T): T => task();
  return Object.assign(run, { limit });
}

const moving = adaptive(3);
console.log(moving(() => 5), moving.limit, moving(() => "x"), moving.limit);

const still = fixed(9);
console.log(still(() => 1), still.limit);

// One read, two functions: which has a getter is the function's to say.
const report = (limiter: Limiter): string => `limit ${limiter.limit}`;
console.log(report(moving), report(still));

export {};
