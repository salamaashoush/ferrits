// bun-diverges: bun has its own `util.inspect` and breaks every object over
// several lines, which `examples/conformance/console_util.ts` already covers.
// The keys and the JSON agree; only the formatting of the printed objects does
// not.
// An optional property is a property only once something writes one.
//
// The layout has a slot for `x?: number` whether or not any literal put a
// value in it, and JavaScript lists only the ones that were put there. The
// slot cannot answer that, so a layout with an optional property carries a
// word of presence bits after its fields and the walks that enumerate read it.
// A layout with no optional property has nothing that can be absent and
// carries no word.
//
// The two cases that look the same and are not: a property left out of the
// literal is absent, and one written as `undefined` is present holding
// `undefined`. `Object.keys` tells them apart and `JSON.stringify` does not,
// which is why both are here.
interface P {
  x?: number;
  y: number;
  tag?: string;
}

const never: P = { y: 2 };
const some: P = { x: 1, y: 2 };
const all: P = { x: 1, y: 2, tag: "t" };
const explicit: P = { x: undefined, y: 2 };

console.log(Object.keys(never).join(","));
console.log(Object.keys(some).join(","));
console.log(Object.keys(all).join(","));
console.log(Object.keys(explicit).join(","));

// The printer is the visible half: this used to say `{ x: undefined, y: 2 }`
// for an object that never had an `x`.
console.log(never);
console.log(some);
console.log(all);
console.log(explicit);
console.log([never, all]);

// `JSON.stringify` skips `undefined` whichever way it got there, so all four
// of these agree with node for a different reason than the keys do.
console.log(JSON.stringify([never, some, all, explicit]));

// A spread carries the source's presence, not the source's slots: `{ ...never }`
// has no `x` either. Adding a key beside the spread is a different question and
// is refused: `{ ...never, x: 5 }` enumerates `y` before `x` where every other
// literal here enumerates `x` first, and one layout has one property order.
const copied: P = { ...never };
console.log(Object.keys(copied).join(","));
console.log(copied);

// A property written later is present from then on.
const grown: P = { y: 2 };
console.log(Object.keys(grown).length);
grown.tag = "late";
console.log(Object.keys(grown).join(","), grown.tag);

// A required property that admits `undefined` is a different thing: it has to
// be written, so it is always there.
interface Q {
  a: number | undefined;
  b: number;
}
const q: Q = { a: undefined, b: 1 };
console.log(Object.keys(q).join(","), JSON.stringify(q));
console.log(q);

// `Object.values` and `Object.entries` answer over the same set as the keys.
// They need every property to have one type, so this is a second interface
// rather than a second reading of `P`.
interface R {
  a?: number;
  b?: number;
}
const half: R = { b: 2 };
const full: R = { a: 1, b: 2 };
console.log(Object.values(half).length, Object.entries(half).length);
console.log(JSON.stringify(Object.values(half)), JSON.stringify(Object.entries(half)));
console.log(JSON.stringify(Object.entries(full)));

// `delete` removes it, which is what the bit is for: storing `undefined` is
// what makes a property one, so the store `delete` lowers to would otherwise
// have put it back.
const dropped: R = { a: 1, b: 2 };
delete dropped.a;
console.log(Object.keys(dropped).join(","), JSON.stringify(Object.values(dropped)));
console.log(dropped);
console.log(JSON.stringify(dropped));

// An optional field holding a fraction is still holding a fraction after a
// `??`. The representation is about the payload and not about whether it is
// there, and `is_num` answered false for `Opt(Num)`: the field never demoted
// to a double, the integer literal on the right of the `??` made the join an
// integer, and the truthful reading of the left was lost. Nothing said so --
// it was a wrong number rather than a refusal, and the shape a caller writes
// it in is the commonest one there is.
interface Fractional {
  scale?: number;
  bias?: number;
}
const frac: Fractional = { scale: 0.5, bias: 0.25 };
console.log(frac.scale, frac.scale ?? 0, frac.scale ?? 1.5);
console.log(frac.bias ?? 0, (frac.scale ?? 0) + (frac.bias ?? 0));

// The same through a function's options bag, which is where it was found.
function scaled(v: number, o: Fractional = {}): number {
  return v * (o.scale ?? 1) + (o.bias ?? 0);
}
console.log(scaled(10), scaled(10, { scale: 0.5 }), scaled(10, { scale: 0.25, bias: 0.5 }));

// And on a class field, which demotes through the other of the two paths.
class Holder {
  value?: number;
  constructor(value?: number) {
    this.value = value;
  }
}
console.log(new Holder(0.75).value ?? 0, new Holder().value ?? 0.5);

// A property the source records as absent is not an own property there, so a
// spread carries nothing for it and whatever an earlier source put in the slot
// stays. The presence word is ORed across the sources, so the property is
// still there; what used to happen is that the value was overwritten with the
// later source's `undefined` while the word went on saying it was present.
const bothParts: Fractional = { scale: 0.5, bias: 0.25 };
const biasOnly: Fractional = { bias: 4 };
const merged = { ...bothParts, ...biasOnly };
console.log(merged, Object.keys(merged));
console.log({ ...biasOnly, ...({} as Fractional) }, { ...({} as Fractional), ...biasOnly });
