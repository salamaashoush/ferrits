// bun-diverges: bun's `TracingChannel` has no `hasSubscribers`, so it answers
// `undefined` where node answers a boolean. Every other line here agrees.
// tsc-diverges: TS18046 -- `@types/node` types a subscriber's message
// `unknown` even though `Channel` is generic in it, so a program that reads
// the message it published back has to narrow a value it wrote three lines
// earlier. The types here carry it, which is what node's runtime does.
// tsc-diverges: TS2345 -- the same thing seen from the other side: a listener
// that names the message type is not assignable to `ChannelListener`.
// `node:diagnostics_channel`, which is a named publish/subscribe that costs a
// null check when nobody is listening.
//
// The lines worth pinning are the ones a tracing library depends on: a channel
// is interned by name so two lookups are one object, a message published with
// nobody listening goes nowhere, a subscriber is handed the message and the
// channel's name in that order, and a tracing channel is five channels named
// `tracing:<name>:<phase>` with a `hasSubscribers` that answers for all five
// at once.
//
// The message type is written at the `channel` call. Node's own declarations
// are generic in exactly that, so a subscriber is handed the type the
// publisher wrote rather than something to narrow.
import dc, { Channel } from "node:diagnostics_channel";

interface Msg {
  id: number;
  what: string;
}

const ch = dc.channel<Msg>("example.request");
console.log(ch.name, ch.hasSubscribers);

// Nobody listening, so this goes nowhere. A publisher asks first for exactly
// this reason: the message it would have built costs nothing.
ch.publish({ id: 1, what: "dropped" });

ch.subscribe((message, name) => {
  console.log("first", name, message.id, message.what);
});
console.log(ch.hasSubscribers);
ch.publish({ id: 2, what: "seen" });

// Two subscribers run in the order they were registered.
const second = (message: Msg, name: string): void => {
  console.log("second", name, message.id);
};
ch.subscribe(second);
ch.publish({ id: 3, what: "both" });

// `unsubscribe` matches by function identity, so it takes the same value that
// was passed in and a lambda written at the call removes nothing.
ch.unsubscribe(second);
ch.publish({ id: 4, what: "one again" });

// Interned by name: two lookups are one channel, which is what lets a library
// publish on a name a program elsewhere subscribed to.
const same = dc.channel<Msg>("example.request");
console.log(same === ch, same.hasSubscribers);

// And the same operations reached by name, which is what a subscriber that
// does not hold the channel has.
console.log(dc.hasSubscribers("example.other"));
dc.subscribe("example.other", (message, name) => {
  console.log("by name", name, typeof message);
});
console.log(dc.hasSubscribers("example.other"));
dc.channel<Msg>("example.other").publish({ id: 5, what: "reached" });

// A tracing channel is five channels under one object. The names are node's,
// and the object is made fresh each time while the five it holds are not.
const trace = dc.tracingChannel<Msg>("example.handler");
console.log(trace.start.name, trace.end.name);
console.log(trace.asyncStart.name, trace.asyncEnd.name, trace.error.name);
const again = dc.tracingChannel<Msg>("example.handler");
console.log(again === trace, again.start === trace.start);

// `hasSubscribers` on a tracing channel answers for all five at once, which is
// what a caller asks before it builds a store it would otherwise throw away.
console.log(trace.hasSubscribers);
trace.error.subscribe((message, name) => {
  console.log("error phase", name, message.id);
});
console.log(trace.hasSubscribers, trace.start.hasSubscribers);
trace.start.publish({ id: 6, what: "no listener" });
trace.error.publish({ id: 7, what: "listener" });

// Unsubscribing answers whether it removed one, which is what node reports and
// what a program checking its own bookkeeping reads. `@types/node` types the
// channel's own as `void` and the module's as `boolean`, for one operation
// node returns a boolean from either way; node is the reference the contract
// names, so a program that *tests* the result is a declared `TS1345` and
// `examples/leaks/diagnostics_channel.ts` is where one does.
const alone = (message: Msg, name: string): void => {
  console.log("alone", name, message.id);
};
const solo = dc.channel<Msg>("example.solo");
solo.subscribe(alone);
console.log("removed:", solo.unsubscribe(alone), "| again:", solo.unsubscribe(alone));
console.log("by name:", dc.unsubscribe("example.other", alone));

// A tracing channel's own registration takes a handler per named sub-channel,
// and the object is the one a program keeps: node matches a subscriber by
// function identity, so the same object has to unsubscribe what it subscribed.
const phases = {
  start: (message: Msg, name: string): void => {
    console.log("phase start", name, message.id);
  },
  end: (message: Msg, name: string): void => {
    console.log("phase end", name, message.id);
  },
};
const watched = dc.tracingChannel<Msg>("example.phases");
console.log("before:", watched.hasSubscribers);
watched.subscribe(phases);
console.log("after:", watched.hasSubscribers);
watched.start.publish({ id: 8, what: "one" });
watched.end.publish({ id: 9, what: "two" });
// An unwatched phase reaches nobody.
watched.error.publish({ id: 10, what: "unheard" });

// The answer is not "did anything happen": one name of two that was never
// subscribed makes it false, and the other is still removed.
const half = { start: phases.start, error: phases.end };
console.log("half:", watched.unsubscribe(half));
console.log("the rest:", watched.unsubscribe(phases));
console.log("now:", watched.hasSubscribers);

// A channel and a tracing channel held as `T | null`, which is a nullable
// pointer rather than a boxed one. Both carry the message type, so neither
// has a row in `ty::BUILTINS` and `Ty::is_ptr` has to name them itself; it
// did not, and the optional was laid out as a box holding a double while the
// channel went in as a pointer.
const spare: Channel<Msg> | null = dc.channel<Msg>("example.spare");
// The same type written through the namespace, which is how a program that
// imports the module as one writes it. A type carrying another type has no row
// in `ty::BUILTINS`, which is the only place the qualified lookup used to
// look, so `dc.Channel<Msg>` read as "names no module this file imported as a
// namespace" while the bare spelling above resolved.
const qualified: dc.Channel<Msg> | null = spare;
console.log("qualified:", qualified === null ? "none" : "some");
const qualifiedPhases: dc.TracingChannel<Msg> | null = watched;
console.log("qualified tracing:", qualifiedPhases === null ? "none" : qualifiedPhases.hasSubscribers);
console.log("nullable channel:", spare === null ? "none" : "some");
if (spare !== null) console.log("published:", spare.publish({ id: 11, what: "spare" }));
export {};
