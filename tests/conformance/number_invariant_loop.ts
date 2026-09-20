function ascending(limit: number): string {
  let sum = 0;
  let steps = 0;
  var last = -7;
  for (var i = -3; i < limit; i++) {
    last = i;
    steps++;
    if (steps === 12) break;
    if ((i & 1) === 0) continue;
    sum += i;
  }
  return `${sum}:${steps}:${last}:${i}`;
}

function descending(limit: number): string {
  let sum = 0;
  let steps = 0;
  let i = 5;
  for (; i > limit; i--) {
    steps++;
    if (steps === 12) break;
    if ((i & 1) === 0) continue;
    sum += i;
  }
  return `${sum}:${steps}:${i}`;
}

function unusual(start: number, limit: number): string {
  let steps = 0;
  let i = start;
  for (; i <= limit; i += 0.5) {
    steps++;
    if (steps === 9) break;
  }
  return `${steps}:${i}:${Object.is(i, -0)}`;
}

function mutated(limit: number): number {
  let sum = 0;
  for (let i = 0; i < limit; i++) {
    sum += i;
    if (i === 2) limit = 1.5;
    if (i === 11) break;
  }
  return sum;
}

function captured(limit: number): number {
  function change(): void { limit = Number.NaN; }
  let sum = 0;
  for (let i = 0; i < limit; i++) {
    sum += i;
    if (i === 2) change();
    if (i === 11) break;
  }
  return sum;
}

function maybeThrow(i: number): number {
  if (i === 3) throw new Error("Salama");
  return i * 2;
}

function throwing(limit: number): string {
  let sum = 0;
  let i = -2;
  let message = "none";
  try {
    for (; i < limit; i++) {
      sum += maybeThrow(i);
      if (i === 11) break;
    }
  } catch (error) {
    if (error instanceof Error) message = error.message;
  }
  return `${sum}:${i}:${message}`;
}

function catching(limit: number): number {
  let sum = 0;
  for (let i = 0; i < limit; i++) {
    try {
      sum += maybeThrow(i);
    } catch (error) {
      if (error instanceof Error) limit = 4;
    }
    if (i === 11) break;
  }
  return sum;
}

const limits = [0, -0, -4, -2.5, 0.25, 1, 1.25, 5, 12, Number.NaN,
  Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY, Number.MAX_VALUE,
  -Number.MAX_VALUE, 9007199254740991, 9007199254740992, 9007199254740994,
  9223372036854774784, 9223372036854775808, 9223372036854777856,
  -9223372036854775808];
for (const limit of limits) {
  console.log(limit, ascending(limit), descending(limit), mutated(limit),
    captured(limit), throwing(limit), catching(limit));
  for (const start of [-3, -0, 0.25, Number.NaN, Number.NEGATIVE_INFINITY]) {
    console.log(start, unusual(start, limit));
  }
}
