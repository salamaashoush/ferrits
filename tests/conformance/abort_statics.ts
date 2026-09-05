// `AbortSignal`'s two statics, which answer a signal nothing owns a
// controller for. `AbortSignal.timeout` is the third and is refused by name:
// its reason is a `TimeoutError` whose message node and bun disagree about,
// and unlike `abort` there is no argument a caller could settle it with.
const seen: string[] = [];

// `abort(reason)`, which is one already at its end. The reason is required for
// the same measured reason `controller.abort` needs one.
console.log("abort:", AbortSignal.abort(new Error("given")).reason?.message);

// `any`, which ends as soon as any source does and carries that one's reason.
const a = new AbortController();
const b = new AbortController();
const c = new AbortController();
const any = AbortSignal.any([a.signal, b.signal, c.signal]);
console.log("before:", any.aborted);
b.abort(new Error("middle"));
console.log("after:", any.aborted, any.reason?.message);
// The first to end decides it, and a later one changes nothing.
c.abort(new Error("later"));
console.log("still:", any.reason?.message);

// A source's own listeners run before a dependent's, which is the standard's
// order: an abort algorithm runs before the signal's own event and a dependent
// is aborted after it.
const src = new AbortController();
const derived = AbortSignal.any([src.signal]);
src.signal.addEventListener("abort", (): void => { seen.push("source"); });
derived.addEventListener("abort", (): void => {
  seen.push(`derived:${derived.reason?.message ?? "none"}`);
});
src.abort(new Error("go"));
console.log(seen.join(" "));

// Sources that had already ended: the first of them wins.
const x = new AbortController();
const y = new AbortController();
x.abort(new Error("first"));
y.abort(new Error("second"));
console.log("both already:", AbortSignal.any([x.signal, y.signal]).reason?.message);

// An empty list is a signal nothing can end, and one derived from a derived
// one passes the reason the whole way.
console.log("empty:", AbortSignal.any([]).aborted);
const deep = new AbortController();
const nested = AbortSignal.any([AbortSignal.any([deep.signal])]);
deep.abort(new Error("deep"));
console.log("nested:", nested.aborted, nested.reason?.message);

export {};
