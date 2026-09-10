export {};

function count(first: number, second?: number): string {
  first = 99;
  return arguments.length + ":" + String(arguments[0]) + ":" + String(arguments[1]);
}
console.log(count(1), count(1, 2));
const indirect = count;
console.log(indirect(3), indirect(3, 4));

function defaulted(value: string = "default"): string {
  return value + ":" + arguments.length + ":" + String(arguments[0]);
}
console.log(defaulted(), defaulted("given"));
const closureDefault = function(value: string = "default"): string {
  return value + ":" + arguments.length + ":" + String(arguments[0]);
};
console.log(closureDefault(), closureDefault(undefined), closureDefault("given"));

function rest(first: string, ...values: number[]): string {
  return arguments.length + ":" + String(arguments[0]) + ":" + String(arguments[2]);
}
console.log(rest("start"), rest("start", 2, 3));
const indirectRest = rest;
console.log(indirectRest("value", 4, 5, 6));

function tuple(...values: [number, string?]): string {
  return arguments.length + ":" + String(arguments[0]) + ":" + String(arguments[1]);
}
console.log(tuple(7), tuple(7, "eight"));

function captured(value: string, other?: string): () => string {
  return () => arguments.length + ":" + String(arguments[0]);
}
console.log(captured("held")(), captured("held", "other")());

function generic<T>(value: T): string {
  return arguments.length + ":" + String(arguments[0]);
}
console.log(generic(42), generic("answer"));

function callbackArgument(callback: () => number): string {
  return typeof arguments[0];
}
const closureArgument = function(callback: () => number): string {
  return typeof arguments[0];
};
console.log(callbackArgument(() => 42), closureArgument(() => 42));

class Counter {
  count(first: number, second?: number): number {
    return arguments.length;
  }
  static count(first: number, second?: number): number {
    return arguments.length;
  }
}
const counter = new Counter();
const bound = counter.count.bind(counter);
console.log(counter.count(1), counter.count(1, 2), bound(1), bound(1, 2));
console.log(Counter.count(1), Counter.count(1, 2));

async function suspended(value: string, other?: string): Promise<string> {
  await Promise.resolve(0);
  return arguments.length + ":" + String(arguments[0]);
}
console.log(await suspended("async"), await suspended("async", "other"));

function optionalRestCount(first?: number, second?: number, ...rest: number[]): number {
  return arguments.length;
}
const countAlias = optionalRestCount;
console.log(optionalRestCount(), optionalRestCount(1), countAlias(1), countAlias(1, 2, 3));

const variadic: Function = function (): void {
  console.log(arguments.length, arguments[0], arguments[2]);
};
variadic(1, "two", true);

function namedVariadic(): void {
  console.log(arguments.length, arguments[0], arguments[2]);
}
const namedIndirect: Function = namedVariadic;
namedIndirect(1, "two", true);

function genericVariadic<T>(first: T): string {
  return String(first) + ":" + arguments.length + ":" + String(arguments[2]);
}
const genericIndirect: Function = genericVariadic;
console.log(genericIndirect("first", 2, true));

class Forwarder {
  count(): string {
    return arguments.length + ":" + String(arguments[2]);
  }
  static count(): string {
    return arguments.length + ":" + String(arguments[2]);
  }
}
const forwarder = new Forwarder();
const methodIndirect: Function = forwarder.count.bind(forwarder);
const staticIndirect: Function = Forwarder.count;
console.log(methodIndirect(1, 2, "third"), staticIndirect(1, 2, "third"));

async function asyncVariadic(): Promise<string> {
  await Promise.resolve(0);
  return arguments.length + ":" + String(arguments[2]);
}
const asyncIndirect: Function = asyncVariadic;
const pending: Promise<string> = asyncIndirect(1, 2, "third");
console.log(await pending);

function* generatorVariadic(): Generator<string> {
  yield arguments.length + ":" + String(arguments[2]);
}
const generatorIndirect: Function = generatorVariadic;
const generated: Generator<string> = generatorIndirect(1, 2, "third");
for (const value of generated) console.log(value);

function defaultWithRest(first: string = "default", ...values: string[]): string {
  return first + ":" + values.length;
}
const defaultRestAlias = defaultWithRest;
console.log(defaultWithRest(), defaultRestAlias(), defaultWithRest("given", "extra"));

const asyncAlias = asyncVariadic;
const generatorAlias = generatorVariadic;
console.log(await asyncAlias());
for (const value of generatorAlias()) console.log(value);
