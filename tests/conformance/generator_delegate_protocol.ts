// `yield*` over values whose iterator is an object of the program's own, the
// way Effect's `Effect` hands itself over to the generator `Effect.gen` runs:
// each step's `value` is yielded, what the driver sends goes on to `next`, and
// the last step's `value` is what `yield*` evaluates to.
interface Step<T, A> {
  next(...args: ReadonlyArray<any>): IteratorResult<T, A>;
}
interface Ask {
  readonly label: string;
  [Symbol.iterator](): Step<Ask, unknown>;
}
class Once<T, A> {
  private used = false;
  private readonly held: T;
  constructor(held: T) {
    this.held = held;
  }
  next(a: A): IteratorResult<T, A> {
    if (this.used) return { value: a, done: true };
    this.used = true;
    return { value: this.held, done: false };
  }
}
class AskImpl implements Ask {
  readonly label: string;
  constructor(label: string) {
    this.label = label;
  }
  [Symbol.iterator](): Step<Ask, unknown> {
    return new Once<Ask, unknown>(this);
  }
}
const ask = (label: string): Ask => new AskImpl(label);

function* program(): Generator<Ask, string, unknown> {
  const name = yield* ask("name");
  const city = yield* ask("city");
  return `${name} lives in ${city}`;
}

const answers = new Map<string, unknown>([["name", "Salama"], ["city", "Cairo"]]);
const it = program();
let step = it.next();
while (!step.done) {
  console.log("asked", step.value.label);
  step = it.next(answers.get(step.value.label));
}
console.log(step.value);

// A class whose iterator is a class, typed as itself rather than a view.
class Countdown {
  private n: number;
  constructor(n: number) {
    this.n = n;
  }
  next(): IteratorResult<number, string> {
    if (this.n === 0) return { value: "liftoff", done: true };
    return { value: this.n--, done: false };
  }
}
class Launch {
  private readonly from: number;
  constructor(from: number) {
    this.from = from;
  }
  [Symbol.iterator](): Countdown {
    return new Countdown(this.from);
  }
}
function* launch(): Generator<number, string, undefined> {
  const said = yield* new Launch(3);
  return said.toUpperCase();
}
const l = launch();
for (let s = l.next(); ; s = l.next()) {
  console.log(s);
  if (s.done) break;
}

// A class whose iterator is a generator method, which `yield*` drives as one.
class Pair {
  *[Symbol.iterator](): Generator<string, number, undefined> {
    yield "left";
    yield "right";
    return 2;
  }
}
function* both(): Generator<string, number, undefined> {
  const n = yield* new Pair();
  return n * 10;
}
console.log([...both()]);
const b = both();
console.log(b.next(), b.next(), b.next());
