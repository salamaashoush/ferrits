// `AbortSignal`'s one event, which is the half of the surface that was a
// compile error until now: `aborted`, `reason` and `throwIfAborted` poll, and
// `signal.addEventListener("abort", cleanup)` is what a program written
// against node or the web actually writes.
//
// The standard's spelling only. A signal is an `EventTarget` and not an
// `EventEmitter`, so `signal.on("abort", f)` is a `TypeError` in node and is a
// name this surface does not have here either.

const c = new AbortController();
const seen: string[] = [];

// Registration order is run order, and it is one list: an `addEventListener`
// either side of an `onabort` assignment keeps its place.
c.signal.addEventListener("abort", (e: Event): void => {
  seen.push(`first:${e.type}`);
});
c.signal.onabort = (e: Event): void => {
  seen.push(`attribute:${e.type}`);
};
c.signal.addEventListener("abort", (): void => {
  // The reason is on the signal rather than on the event, which is where node
  // puts it, and it is already set by the time a listener runs.
  seen.push(`reason:${c.signal.reason?.message ?? "none"}`);
});

// Assigning the attribute a second time replaces the first assignment in
// place rather than registering a second listener.
c.signal.onabort = (e: Event): void => {
  seen.push(`attribute2:${e.type}`);
};

// One that is taken off again, matched by identity.
const removed = (): void => { seen.push("removed"); };
c.signal.addEventListener("abort", removed);
c.signal.removeEventListener("abort", removed);

// A lambda written at the `removeEventListener` call is a different function
// and takes nothing off, there and here.
c.signal.addEventListener("abort", (): void => { seen.push("kept"); });
c.signal.removeEventListener("abort", (): void => { seen.push("kept"); });

// The same function registered twice is registered once, which is the
// standard's rule and the opposite of node's `EventEmitter.on`: a
// registration is keyed on the name and the callback.
const twice = (): void => { seen.push("twice"); };
c.signal.addEventListener("abort", twice);
c.signal.addEventListener("abort", twice);

console.log("before", c.signal.aborted, seen.length);
c.abort(new Error("the reason"));
console.log("after", c.signal.aborted, c.signal.reason?.message);
console.log(seen.join(" "));

// The event fires once. A second `abort` does nothing, and a listener
// registered afterwards never runs.
c.abort(new Error("ignored"));
c.signal.addEventListener("abort", (): void => { seen.push("late"); });
console.log("still", seen.length, c.signal.reason?.message);

// A signal nothing ever aborts, whose listeners go with it.
const idle = new AbortController();
idle.signal.addEventListener("abort", (): void => { seen.push("never"); });
console.log("idle", idle.signal.aborted, seen.length);

export {};
