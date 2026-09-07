interface Reader { read(): unknown; }
class Value { read(): number { return 42; } }
const reader: Reader = new Value();
console.log(reader.read());
interface One { format(value: number): string; }
class Format { format(value: number, suffix: string = "!"): string { return String(value) + suffix; } }
const one: One = new Format();
console.log(one.format(7));
interface Pair { total(a: number, b: number): number; }
class Rest { total(...values: number[]): number { let out = 0; for (const n of values) out += n; return out; } }
const pair: Pair = new Rest();
console.log(pair.total(3, 4));

const objectReader: Reader = { read: (): number => 19 };
console.log(objectReader.read());
interface Consumer { accept(callback: (value: number) => unknown): unknown; }
class CallCallback {
  accept(callback: (value: number) => unknown): number {
    const result = callback(8);
    return typeof result === "number" ? result + 1 : 0;
  }
}
const consumer: Consumer = new CallCallback();
console.log(consumer.accept((n: number): number => n * 2));
class DerivedValue extends Value { read(): number { return 63; } }
function asReader(value: Value): Reader { return value; }
console.log(asReader(new DerivedValue()).read());
interface Discard { read(): void; }
class TextValue { read(): string { return "owned" + String(42); } }
const discard: Discard = new TextValue();
discard.read();
console.log("discarded");

interface Factory { make(): () => unknown; }
class NumberFactory { make(): () => number { const captured = 10; return (): number => captured * 3; } }
const factory: Factory = new NumberFactory();
console.log(factory.make()());
interface Invoker { invoke(callback: () => number): unknown; }
class UnknownInvoker { invoke(callback: () => unknown): unknown { return callback(); } }
const invoker: Invoker = new UnknownInvoker();
console.log(invoker.invoke((): number => 29));
interface Throwing { fail(message: string): unknown; }
class Failure { fail(message: string): number { throw new Error(message); } }
const failure: Throwing = new Failure();
try { failure.fail("caught"); } catch (error) { console.log(error instanceof Error ? error.message : "unexpected"); }
