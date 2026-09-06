// `Exclude<T, U>` is `T extends U ? never : T`, so a `T` with nothing to
// distribute over is itself or nothing. That is tsc's own answer and it is
// what an erased type parameter reaches: `Exclude<unknown, string>` is
// `unknown`, and Effect writes 296 of those. It read as "`Exclude` needs a
// union" before, which is true of the set case and of nothing else.
type KeptNumber = Exclude<number, string>;
type DroppedNumber = Extract<number, number>;
type FromSet = Exclude<"a" | "b" | "c", "a">;
type FromUnknown = Exclude<unknown, string>;
type FromNever = Extract<never, string>;

const kept: KeptNumber = 1;
const dropped: DroppedNumber = 2;
const set: FromSet = "b";
const wide: FromUnknown = "anything";
const none: Array<FromNever> = [];

console.log(kept, dropped, set, typeof wide, none.length);
