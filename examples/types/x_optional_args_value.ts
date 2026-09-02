// A parameter left off, through a function *type* rather than a signature.
// `b?: string` and `b: string | undefined` are one `Ty` here, both being
// `string | undefined`, so the `?` is a count kept beside the parameters
// rather than anything the list itself says. The call site hands over every
// parameter whatever the source wrote, because a closure is reached through a
// pointer, and the one that was left off is `undefined`.
function run(f: (a: number, b?: string) => string): string { return f(1); }
console.log(run((a, b) => `${a}${b ?? "-"}`));

// The same through the other two ways a function type is written: a call
// signature, and a method on an interface a class satisfies.
interface Pad { (v: number, width?: number): string }
const pad: Pad = (v, width) => `${v}`.padStart(width ?? 3, "0");
console.log(pad(7), pad(7, 5));

interface Sink { write(s: string, times?: number): string }
class Buf implements Sink {
  write(s: string, times: number = 1): string { return s.repeat(times); }
}
const sink: Sink = new Buf();
console.log(sink.write("ab"), sink.write("ab", 3));

// A default the caller left off still runs, and so does one it wrote
// `undefined` for: a lambda tests the value rather than a count, which is
// what a default means in JavaScript.
const tag: (a: number, b?: string) => string = (a, b = "z") => `${a}${b}`;
console.log(tag(1), tag(2, undefined), tag(3, "q"));
