import { strictEqual } from "node:assert";

interface Box { x: number }
interface Nested { box: Box }
interface Optional { x?: number }
interface ReadonlyBox { readonly x: number }

function source(x: number) { return { x }; }
function wrapped(x: number): Box { return source(x); }
function nullable(x: number): Box | null { return source(x); }
function nested(x: number): Nested { return { box: source(x) }; }
function optional(x: number): Optional { return source(x); }
function readonly(x: number): ReadonlyBox { return source(x); }
function parameter(box: Box): number { return box.x; }
function generic<T>(value: T): T { return value; }
function captured(x: number): Box {
  let box: Box = { x: 0 };
  function replace(): void { box = source(x); }
  replace();
  return box;
}

const values = [12.5, -3.25, -0, NaN, Infinity, -Infinity, Number.MIN_VALUE, 7];
for (const value of values) {
  const direct: Box = source(value);
  const array: Box[] = [source(value), wrapped(value)];
  const tuple: [Box, number] = [source(value), value];
  const results = [wrapped(value).x, nullable(value)!.x, nested(value).box.x,
    optional(value).x!, readonly(value).x, parameter(source(value)),
    generic<Box>(source(value)).x, captured(value).x, direct.x,
    array[0]!.x, array[1]!.x, tuple[0].x];
  for (const result of results) strictEqual(Object.is(result, value), true);
}
console.log("structural number representations preserved");
