export {};

async function answer(): Promise<string> {
  return "answer";
}
const indirect: Function = answer;
console.log(await indirect());

async function number(): Promise<number> {
  return 42;
}
const numberIndirect: Function = number;
console.log(await numberIndirect());

class Box {
  readonly value: number;
  constructor(value: number) {
    this.value = value;
  }
}
async function object(): Promise<Box> {
  return new Box(7);
}
const objectIndirect: Function = object;
const box = await objectIndirect();
console.log(box instanceof Box, (box as Box).value);

async function nothing(): Promise<void> {}
const nothingIndirect: Function = nothing;
console.log(await nothingIndirect());

async function rejected(): Promise<string> {
  throw new Error("rejected");
}
const rejectedIndirect: Function = rejected;
try {
  await rejectedIndirect();
} catch (error) {
  if (error instanceof Error) console.log(error.message);
}

async function unknown(value: unknown): Promise<unknown> {
  return await value;
}
console.log(await unknown(Promise.resolve(true)), await unknown("plain"));
console.log(await unknown(null), await unknown(undefined));

const events: string[] = [];
async function ordered(value: any): Promise<void> {
  events.push("before");
  const result = await value;
  events.push(String(result));
}
const task = ordered(7);
events.push("outside");
await task;
console.log(events.join(","));
