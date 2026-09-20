import { strictEqual } from "node:assert";

async function* value(input: Promise<string>): AsyncGenerator<string> {
  yield await input;
}

let resolveValue: (value: string) => void = () => {};
const valueInput = new Promise<string>(resolve => { resolveValue = resolve; });
const valueStep = value(valueInput).next();
const text = "Salama pending value " + "x".repeat(1000);
resolveValue(text);
const answer = await valueStep;
strictEqual(answer.done, false);
strictEqual(answer.value, text);

const reason = new Error("Salama rejected the generator await");
let rejectedFinally = 0;
async function* rejecting(input: Promise<string>): AsyncGenerator<string> {
  try { yield await input; }
  finally { rejectedFinally++; }
}

let rejectValue: (reason: Error) => void = () => {};
const rejectionInput = new Promise<string>((_resolve, reject) => { rejectValue = reject; });
const rejectedStep = rejecting(rejectionInput).next();
rejectValue(reason);
let caught = false;
try { await rejectedStep; } catch (error) { caught = error === reason; }
strictEqual(caught, true);
strictEqual(rejectedFinally, 1);

let queuedFinally = 0;
async function* queue(input: Promise<bigint>): AsyncGenerator<bigint> {
  try {
    yield await input;
    yield (1n << 190n) + 17n;
  } finally { queuedFinally++; }
}

let resolveQueue: (value: bigint) => void = () => {};
const queueInput = new Promise<bigint>(resolve => { resolveQueue = resolve; });
const iterator = queue(queueInput);
const first = iterator.next();
const second = iterator.next();
const last = iterator.next();
resolveQueue(1n << 211n);
const firstResult = await first;
strictEqual(firstResult.done, false);
strictEqual(firstResult.value, 1n << 211n);
const secondResult = await second;
strictEqual(secondResult.done, false);
strictEqual(secondResult.value, (1n << 190n) + 17n);
strictEqual((await last).done, true);
strictEqual(queuedFinally, 1);

let rejectQueue: (reason: Error) => void = () => {};
const failedInput = new Promise<string>((_resolve, reject) => { rejectQueue = reject; });
const failing = rejecting(failedInput);
const failed = failing.next();
const afterFailure = failing.next();
const exhausted = failing.next();
rejectQueue(reason);
caught = false;
try { await failed; } catch (error) { caught = error === reason; }
strictEqual(caught, true);
strictEqual((await afterFailure).done, true);
strictEqual((await exhausted).done, true);
strictEqual(rejectedFinally, 2);

caught = false;
try { await rejecting(Promise.reject(reason)).next(); }
catch (error) { caught = error === reason; }
strictEqual(caught, true);
strictEqual(rejectedFinally, 3);

let ignoredEffects = 0;
let resolveIgnored: (value: string) => void = () => {};
const ignoredInput = new Promise<string>(resolve => { resolveIgnored = resolve; });
async function* ignored(input: Promise<string>): AsyncGenerator<string> {
  const value = await input;
  ignoredEffects++;
  yield value;
}
ignored(ignoredInput).next();
resolveIgnored(text);
await Promise.resolve();
await Promise.resolve();
strictEqual(ignoredEffects, 1);

let resumedEntries = 0;
let reentrantFinally = 0;
let reentrantIterator: AsyncGenerator<number>;
const reentrantSteps: Promise<{ value: number | undefined; done: boolean }>[] = [];
async function* reentrant(): AsyncGenerator<number> {
  try {
    await Promise.resolve();
    resumedEntries++;
    if (resumedEntries === 1) reentrantSteps.push(reentrantIterator.next());
    yield 1;
    yield 2;
  } finally { reentrantFinally++; }
}
reentrantIterator = reentrant();
const reentrantFirst = await reentrantIterator.next();
strictEqual(resumedEntries, 1);
strictEqual(reentrantFirst.done, false);
strictEqual(reentrantFirst.value, 1);
strictEqual(reentrantSteps.length, 1);
const reentrantSecond = await reentrantSteps[0]!;
strictEqual(reentrantSecond.done, false);
strictEqual(reentrantSecond.value, 2);
strictEqual((await reentrantIterator.next()).done, true);
strictEqual((await reentrantIterator.next()).done, true);
strictEqual(reentrantFinally, 1);
console.log("async generator pending lifetime: ok", rejectedFinally, queuedFinally, ignoredEffects);
