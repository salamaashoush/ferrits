// `new Promise` taking its value type from where the promise is going.
//
// The type is written once, on the binding or on the return, which is where
// `tsc` reads it from too. Without the hint the executor's `resolve` took a
// `void`, so the call inside it was an error naming a type the program never
// wrote and every one of these had to repeat itself as `new Promise<T>`.

const one: Promise<number> = new Promise((res) => res(1));
console.log(await one);

const later: Promise<string> = new Promise((res) => {
  setTimeout(() => res("late"), 1);
});
console.log(await later);

// A return type is a hint the same way an annotation is.
function make(): Promise<number> {
  return new Promise((res) => res(2));
}
console.log(await make());

// And so is a parameter's, through the argument.
async function take(p: Promise<string>): Promise<string> {
  return await p;
}
console.log(await take(new Promise((res) => res("through"))));

// The rejecting half, where the executor names both.
const bad: Promise<number> = new Promise((_res, rej) => {
  rej(new Error("rejected"));
});
try {
  await bad;
} catch (e) {
  console.log((e as Error).message);
}

// An explicit type argument still wins over the hint, and a `Promise<void>`
// resolves with a value a call may leave out.
const done: Promise<void> = new Promise<void>((res) => res(undefined));
await done;
console.log("done");

// An array of them, where the element type is the hint each one reads.
const many: Promise<number>[] = [new Promise((res) => res(3)), new Promise((res) => res(4))];
console.log((await Promise.all(many)).join(","));

export {};
