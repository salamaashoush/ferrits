export {};

function* values(): Generator<string> {
  try {
    yield "sashoush";
    yield "second";
  } finally {
    console.log("closed");
  }
}
const stopped = values();
for (const value of stopped) {
  console.log(value);
  break;
}
console.log(stopped.next().done);

function first(): string {
  for (const value of values()) return value;
  return "empty";
}
console.log(first());

for (const value of values()) {
  console.log(value);
  continue;
}

function* finalYield(): Generator<number> {
  try {
    yield 1;
    yield 2;
  } finally {
    console.log("closing yield");
    yield 3;
    console.log("closed yield");
  }
}
const yielding = finalYield();
for (const value of yielding) { console.log(value); break; }
console.log(yielding.next().done);

const thrown = values();
try {
  for (const value of thrown) {
    console.log(value);
    throw "body failure";
  }
} catch (error) { console.log(error); }
console.log(thrown.next().done);

function* nested(): Generator<number> {
  try {
    yield* finalYield();
  } finally { console.log("outer closed"); }
}
const delegated = nested();
for (const value of delegated) { console.log(value); break; }
console.log(delegated.next().done);

const destructured = values();
const [head] = destructured;
console.log(head, destructured.next().done);

const restSource = values();
const [, ...tail] = restSource;
console.log(tail, restSource.next().done);

const unopened = values();
const [] = unopened;
console.log(unopened.next().done);

function* short(): Generator<number> { yield 0; }
const [zero, missing = 42, ...empty] = short();
console.log(zero, missing, empty);

function* failingClose(): Generator<number> {
  try { yield 1; }
  finally { console.log("failing cleanup"); throw "close failure"; }
}
try {
  for (const value of failingClose()) { console.log(value); break; }
} catch (error) { console.log(error); }
try {
  for (const value of failingClose()) { console.log(value); throw "original failure"; }
} catch (error) { console.log(error); }
for (const value of values()) { console.log(value); break; }

function* nullable(): Generator<number | null> { yield null; }
const [keptNull = 42] = nullable();
console.log(keptNull);

function failDefault(): number { throw "default failure"; }
function* absent(): Generator<number | undefined> {
  try { yield undefined; yield 2; }
  finally { console.log("default closed"); }
}
const defaultSource = absent();
try {
  const [value = failDefault()] = defaultSource;
  console.log(value);
} catch (error) { console.log(error); }
console.log(defaultSource.next().done);

const cursor = Iterator.from([10, 20, 30]);
const [cursorHead] = cursor;
console.log(cursorHead, cursor.next().value);
const [...cursorTail] = cursor;
console.log(cursorTail, cursor.next().done);

function* failingBody(): Generator<number> { throw "generator failure"; }
const failing = failingBody();
try { failing.next(); } catch (error) { console.log(error); }
console.log(failing.next().done);
