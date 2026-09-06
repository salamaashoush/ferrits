// `keyof unknown` and `keyof object` are `never`, which is tsc's own answer:
// neither names a property. An erased type parameter is what reaches one,
// `[K in keyof T]` over it being how a library writes a mapped type it means
// to hold nothing, and it read as "`keyof` needs an object" here.
type FromUnknown = keyof unknown;
type FromObject = keyof object;
type Mapped<T> = { [K in keyof T]: T[K] };

const none: Array<FromUnknown> = [];
const alsoNone: Array<FromObject> = [];
const empty: Mapped<unknown> = {};

console.log(none.length, alsoNone.length, JSON.stringify(empty));
