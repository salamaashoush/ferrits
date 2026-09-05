// Timers armed and cleared and armed again, which is what a server with a
// timeout per connection does.
//
//   ./target/release/tsllvm build --stats examples/leaks/timers.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// Three shapes could go wrong and none of them is a count `--rc-check` can
// see. A timer holds the closure it will call and the async context it was
// armed in, and one that is cleared rather than fired has to give both back; a
// repeating timer is armed again from inside its own callback, so what it held
// last time has to go before what it holds this time replaces it; and the
// handle a program keeps outlives the timer, so the two point at each other
// and only one of them owns anything.
const TURNS = Number(process.argv[2] ?? "500");

let sink = 0;
let turn = 0;

function next(): void {
  turn++;
  if (turn > TURNS) {
    console.log("turns:", turn - 1, "sink:", sink);
    return;
  }
  const label = "turn-" + String(turn);

  // Armed and cleared, which is the one that never fires. The closure captures
  // a string, so a timer that kept it would keep that too.
  const dropped = setTimeout(() => {
    sink += label.length;
  }, 50);
  clearTimeout(dropped);

  // Armed and forgotten: the handle goes out of scope while the timer is still
  // on the heap, which is the case where the two have to stop naming each
  // other without either being freed twice.
  const forgotten = setTimeout(() => {
    sink += 1;
  }, 1);
  forgotten.unref();
  forgotten.ref();
  sink += forgotten.hasRef() ? 1 : 0;

  // A repeating timer that stops itself, which is the one that re-arms from
  // inside its own callback.
  let ticks = 0;
  const every = setInterval(() => {
    ticks++;
    sink += label.length;
    if (ticks < 2) {
      return;
    }
    clearInterval(every);
    next();
  }, 1);
}

next();
export {};
