export {};

const source: Promise<unknown> = Promise.resolve("value");
function text(): Promise<string>;
function text(): Promise<unknown> { return source; }

const narrow = text();
console.log(narrow === source, await narrow, await narrow);
console.log(await narrow.then(value => value.toUpperCase()));
console.log(await narrow.catch(() => "fallback"));
console.log(await narrow.finally(() => console.log("finally")));
console.log(await Promise.resolve(1).then(() => narrow));
console.log(await Promise.any([narrow]));
console.log(await Promise.race([narrow]));
const settled = await Promise.allSettled([narrow]);
for (const item of settled) {
  if (item.status === "fulfilled") console.log(item.value.toUpperCase());
}
const all = await Promise.all([narrow, Promise.resolve("other")]);
console.log(all.join(","));

const numberSource: Promise<unknown> = Promise.resolve(42);
function number(): Promise<number>;
function number(): Promise<unknown> { return numberSource; }
console.log((await number()) + 1);
console.log(await number().then(value => value * 2));
console.log((await Promise.all([number(), Promise.resolve(7)])).join(","));

const widened: Promise<unknown> = Promise.resolve("wide");
const wideValue = await widened;
if (typeof wideValue === "string") console.log(wideValue.toUpperCase());

const logical: Promise<unknown> = Promise.resolve(true);
const logicalValue = await logical;
console.log(typeof logicalValue, logicalValue === true);
const missing: Promise<unknown> = Promise.resolve(undefined);
console.log((await missing) === undefined);

const arraySource: Promise<unknown> = Promise.all([Promise.resolve(3)]);
console.log(Array.isArray(await arraySource));

class Box {
  readonly value: string;
  constructor(value: string) { this.value = value; }
}
const boxSource: Promise<unknown> = Promise.resolve(new Box("box"));
function box(): Promise<Box>;
function box(): Promise<unknown> { return boxSource; }
console.log((await box()).value);

const callbackSource: Promise<unknown> = Promise.resolve((value: number) => value + 2);
function callback(): Promise<(value: number) => number>;
function callback(): Promise<unknown> { return callbackSource; }
console.log((await callback())(40));
