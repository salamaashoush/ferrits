// tsc-diverges: TS1345 -- `@types/node` types `channel.unsubscribe` as `void`
// and the module's own as `boolean`, for one operation node returns a boolean
// from either way; node is the reference the contract names.
// tsc-diverges: TS2345 -- and it types a subscriber as taking `unknown`, so a
// handler written for the message this channel carries is not assignable to
// it.
// tsc-diverges: TS2322 -- the same thing where the handlers are an object.
//
// `node:diagnostics_channel`'s subscriptions, at two sizes.
//
//   ./target/release/tsllvm build --stats examples/leaks/diagnostics_channel.ts -o /tmp/t
//   /tmp/t 200 && /tmp/t 400
//
// `live=` on the last line has to be the same at both sizes. A subscription
// holds the closure it was given and an unsubscription gives it back, so what
// this measures is that the two balance: a handler registered and removed in a
// loop must not accumulate, and one left registered when the channel is let go
// must not be leaked either.
//
// The tracing channel is the one worth measuring twice. Its registration takes
// five names at once, and the five channels it holds outlive the object that
// names them, so the closures they keep are what a walk could lose.
import dc from "node:diagnostics_channel";

type Msg = { id: number };

const TURNS = Number(process.argv[2] ?? "200");

let seen = 0;
for (let i = 0; i < TURNS; i++) {
  const one = (message: Msg, name: string): void => {
    seen += message.id + name.length;
  };

  // Registered, published to, and removed.
  const plain = dc.channel<Msg>("leaks.plain");
  plain.subscribe(one);
  plain.publish({ id: 1 });
  seen += plain.unsubscribe(one) ? 1 : 0;

  // Registered and left there, which the channel registry holds for the life
  // of the program: the same name is one channel, so this replaces nothing and
  // has to be removed by hand.
  const kept = dc.channel<Msg>("leaks.kept");
  kept.subscribe(one);
  kept.publish({ id: 2 });
  seen += kept.unsubscribe(one) ? 1 : 0;

  // The five at once, by name.
  const phases = {
    start: one,
    end: one,
    error: one,
  };
  const trace = dc.tracingChannel<Msg>("leaks.trace");
  trace.subscribe(phases);
  trace.start.publish({ id: 3 });
  trace.error.publish({ id: 4 });
  seen += trace.hasSubscribers ? 1 : 0;
  seen += trace.unsubscribe(phases) ? 1 : 0;

  // One name of two that was never registered, which removes the other and
  // answers false.
  const half = { start: one, asyncEnd: one };
  trace.subscribe({ start: one });
  seen += trace.unsubscribe(half) ? 0 : 1;
}
console.log("seen:", seen > 0);
