// A union of iterables walked by `for...of` runs the loop its member's own
// type gets, and spread reads each member's values. Reading every member into
// one array before the loop missed what the body added to the table or the
// array it walked, and pulled a generator that never ends forever.

function pick(flag: boolean): number[] | Set<number> {
  return flag ? [1, 2] : new Set([1, 2]);
}

const set = pick(false);
for (const x of set) {
  console.log("set", x);
  if (set instanceof Set && set.size < 4) set.add(set.size + 1);
}

const grown = pick(true);
for (const x of grown) {
  console.log("array", x);
  if (Array.isArray(grown) && grown.length < 4) grown.push(grown.length + 1);
}

function* naturals(): Generator<number> {
  let i = 0;
  while (true) {
    console.log("pull", i);
    yield i++;
  }
}
function source(flag: boolean): Generator<number> | number[] {
  return flag ? naturals() : [9];
}
for (const x of source(true)) {
  if (x >= 2) break;
  console.log("got", x);
}
for (const x of source(false)) console.log("listed", x);

function shims(flag: boolean): Map<string, [string, string][]> | undefined {
  return flag ? new Map([["tsc", [[".cmd", "@echo off"], ["", "#!/bin/sh"]]]]) : undefined;
}
for (const flag of [true, false]) {
  const texts: string[] = [];
  for (const [bin, files] of shims(flag) ?? []) {
    for (const [suffix, text] of files) texts.push(`${bin}${suffix}`, text);
  }
  console.log(flag, texts);
}

function entries(
  source: Record<string, number> | Map<string, number> | undefined,
): Record<string, number> | undefined {
  const pairs = [...(source instanceof Map ? source : Object.entries(source ?? {}))]
    .sort(([a], [b]) => (a < b ? -1 : 1))
    .map(([key, value]) => [key, value * 10] as const);
  return pairs.length > 0 ? Object.fromEntries(pairs) : undefined;
}
console.log(entries(new Map([["b", 2], ["a", 1]])));
console.log(entries({ y: 4, x: 3 }));
console.log(entries(undefined));

function mixed(flag: boolean): string[] | Set<number> {
  return flag ? ["a", "b"] : new Set([7, 8]);
}
for (const flag of [true, false]) {
  const readers: (() => string)[] = [];
  for (const v of mixed(flag)) {
    if (v === "b" || v === 8) continue;
    readers.push(() => `${typeof v} ${v}`);
  }
  console.log(readers.map((read) => read()));
  console.log([...mixed(flag)]);
}

function firstLarge(rows: Map<string, number> | [string, number][]): string | undefined {
  for (const [key, value] of rows) {
    if (value > 1) return key;
  }
  return undefined;
}
console.log(firstLarge(new Map([["one", 1], ["two", 2]])), firstLarge([["three", 3]]), firstLarge([]));
