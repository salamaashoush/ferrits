// A program's classes over `Event` and `EventTarget`, made and dropped every
// turn.
//
//   ./target/release/ferrits build --stats tests/leaks/event_subclass.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. The instance is
// the runtime's own value and the fields the class adds are a block that
// value owns, so what could leak is the block: a string in it, and a
// listener in a target's block that captured the target.

const TURNS = Number(process.argv[2] ?? "500");

class Tick extends Event {
  label: string;
  constructor(n: number) {
    super("tick");
    this.label = "tick " + n;
  }
}

class Clock extends EventTarget {
  ticks = 0;
  names: string[] = [];
  onTick = (e: Event): void => {
    this.ticks++;
    if (e instanceof Tick) this.names.push(e.label);
  };
  constructor() {
    super();
    this.addEventListener("tick", this.onTick);
  }
}

// Assigned out of the loop so each clock escapes rather than being kept in
// the frame, where nothing would count it.
let last: Clock | null = null;
let total = 0;
for (let i = 0; i < TURNS; i++) {
  const clock = new Clock();
  clock.dispatchEvent(new Tick(i));
  clock.dispatchEvent(new Event("tick"));
  total += clock.ticks + clock.names.length;
  last = clock;
}
console.log(total, last === null ? 0 : last.names[0]);

// An event kept past its dispatch, held only by an array of the base type,
// so the block outlives every name the program gave its class.
const kept: Event[] = [];
for (let i = 0; i < TURNS; i++) {
  kept.push(new Tick(i));
  if (kept.length > 4) kept.shift();
}
const first = kept[0];
console.log(kept.length, first instanceof Tick ? first.label : "none");
