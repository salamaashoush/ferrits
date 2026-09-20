import { strictEqual } from "node:assert";

// A synchronous generator has no task of its own. Running one to the end
// inside an async function used to settle the task that was current, which is
// the async function's own, so everything after the loop was ignored.
function* letters(): IterableIterator<string> {
  yield "a";
  yield "b";
}

let closed = 0;
function* closing(): IterableIterator<number> {
  try {
    yield 1;
    yield 2;
  } finally { closed++; }
}

async function afterLoop(): Promise<string> {
  const seen: string[] = [];
  for (const letter of letters()) seen.push(letter);
  throw new Error(`Salama threw after ${seen.join(",")}`);
}

async function afterBreak(): Promise<number> {
  let sum = 0;
  for (const value of closing()) {
    sum += value;
    break;
  }
  throw new Error(`Salama threw after ${sum}`);
}

async function afterLoopResolves(): Promise<string> {
  const seen: string[] = [];
  for (const letter of letters()) seen.push(letter);
  await Promise.resolve();
  return seen.join("");
}

async function outcome(work: Promise<unknown>): Promise<string> {
  try {
    return `resolved ${await work}`;
  } catch (error) {
    return `rejected ${(error as Error).message}`;
  }
}

strictEqual(await outcome(afterLoop()), "rejected Salama threw after a,b");
strictEqual(await outcome(afterBreak()), "rejected Salama threw after 1");
strictEqual(closed, 1);
strictEqual(await outcome(afterLoopResolves()), "resolved ab");

// The same inside a method, where the generator is another object's.
class Letters {
  *[Symbol.iterator](): IterableIterator<string> {
    yield "x";
    yield "y";
  }
}

async function method(): Promise<string> {
  let text = "";
  for (const letter of new Letters()) text += letter;
  throw new Error(`Salama threw after ${text}`);
}

strictEqual(await outcome(method()), "rejected Salama threw after xy");
console.log("generator inside async: ok", closed);
