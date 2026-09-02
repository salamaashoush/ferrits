// `EventTarget`, `Event` and `CustomEvent`: the open-set emitter.
//
// Every other emitter here has a closed set of names, so the name at the call
// decides what the listener is handed and the compiler resolves it. This one
// is dispatched at with names nothing knows in advance, which costs nothing:
// the standard says a listener takes one `Event` whatever the name is, so the
// signature is fixed and only the set is open. A program that wants more
// narrows with `instanceof`, which is a read of the event rather than of its
// type: one runtime value serves all five surfaces.
//
// The rules below were read off node 26 rather than out of the specification.
// Three of them are what separate `addEventListener` from `on`.

const t = new EventTarget();
const order: string[] = [];
t.addEventListener("a", () => { order.push("a1"); });
t.addEventListener("b", () => { order.push("b1"); });
t.addEventListener("a", () => { order.push("a2"); });
t.dispatchEvent(new Event("a"));
t.dispatchEvent(new Event("b"));
console.log(order.join(","));

// Registering one function twice for one name registers it once, which `on`
// does not do. The options the second registration carried go with it.
const dedupe = new EventTarget();
let calls = 0;
const bump = (): void => { calls += 1; };
dedupe.addEventListener("x", bump);
dedupe.addEventListener("x", bump);
dedupe.dispatchEvent(new Event("x"));
console.log("dedupe", calls);

// `once` is spent before it runs, so a listener that dispatches the same name
// again cannot see itself still registered.
const once = new EventTarget();
let ran = 0;
once.addEventListener("y", () => { ran += 1; }, { once: true });
once.dispatchEvent(new Event("y"));
once.dispatchEvent(new Event("y"));
console.log("once", ran);

// A listener removed while the dispatch is running is not called, and one
// registered while it is running is not called either.
const during = new EventTarget();
const seen: string[] = [];
const second = (): void => { seen.push("second"); };
const first = (): void => {
  seen.push("first");
  during.removeEventListener("z", second);
  during.addEventListener("z", () => { seen.push("added"); });
};
during.addEventListener("z", first);
during.addEventListener("z", second);
console.log("during", during.dispatchEvent(new Event("z")), seen.join(","));

// `dispatchEvent` answers false where a cancelable event had `preventDefault`
// called on it, and `preventDefault` on one that is not cancelable does
// nothing at all.
const cancel = new EventTarget();
cancel.addEventListener("c", (ev) => { ev.preventDefault(); });
const stoppable = new Event("c", { cancelable: true });
const plain = new Event("c");
console.log(
  "cancel",
  cancel.dispatchEvent(stoppable),
  stoppable.defaultPrevented,
  cancel.dispatchEvent(plain),
  plain.defaultPrevented,
);
console.log("flags", plain.bubbles, plain.cancelable, stoppable.cancelable);

// `CustomEvent.detail` is whatever the program put there, so it is an
// `unknown` rather than node's `any`: the same value, said honestly, and
// narrowed before it is read. `instanceof` is what a listener handed an
// `Event` asks with.
const custom = new EventTarget();
let carried = 0;
let labelled = "";
custom.addEventListener("c", (ev) => {
  if (ev instanceof CustomEvent) {
    const d = ev.detail;
    if (typeof d === "number") carried += d;
    if (typeof d === "string") labelled += d;
  }
});
custom.dispatchEvent(new CustomEvent("c", { detail: 41 }));
custom.dispatchEvent(new CustomEvent("c", { detail: "tag" }));
custom.dispatchEvent(new Event("c"));
console.log("detail", carried, labelled);
console.log("absent", new CustomEvent("q").detail === null);

// Nothing listening is not an error, and neither is removing a registration
// that was never made.
const quiet = new EventTarget();
quiet.removeEventListener("nothing", (): void => {});
console.log("quiet", quiet.dispatchEvent(new Event("nothing")));

// The rest of `Event`: what a dispatch window can be seen to do, and what the
// constructor was told. `eventPhase` is `AT_TARGET` while the listeners are
// running and `NONE` either side of that, there being no tree to capture or
// bubble through; `isTrusted` is false for an event a program built.
const box = new EventTarget();
const built = new Event("phase");
console.log(built.eventPhase, built.isTrusted, built.composed, built.timeStamp >= 0);
box.addEventListener("phase", (e) => console.log("inside:", e.eventPhase, e.isTrusted));
box.addEventListener("phase", () => console.log("and the second"));
box.dispatchEvent(built);
console.log("outside:", built.eventPhase);

// `stopImmediatePropagation` stops the walk before the next listener on this
// object, which is the whole of what it can stop here. `dispatchEvent` still
// answers true: nothing called `preventDefault`.
const halted = new EventTarget();
const stopper = new Event("halt");
halted.addEventListener("halt", (e) => {
  console.log("first");
  e.stopImmediatePropagation();
});
halted.addEventListener("halt", () => console.log("never"));
console.log(halted.dispatchEvent(stopper));

// `stopPropagation` stops nothing, the walk it would have stopped being over
// other objects' listeners.
const walked = new EventTarget();
walked.addEventListener("walk", (e) => e.stopPropagation());
walked.addEventListener("walk", () => console.log("still runs"));
walked.dispatchEvent(new Event("walk"));

// The three flags the constructor takes, each written out.
const flagged = new Event("flags", { bubbles: true, cancelable: true, composed: true });
console.log(flagged.bubbles, flagged.cancelable, flagged.composed);
