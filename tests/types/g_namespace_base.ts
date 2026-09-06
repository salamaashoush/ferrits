import * as bases from "./g_namespace_base_lib.ts";

// Resolve the exported class in its module, but type arguments here.
type Payload = { text: string };
class Derived extends bases.Base {
  override read(): number { return super.read() + 1; }
}
class TextHolder extends bases.RenamedHolder<Payload> {
  text(): string { return this.read().text; }
}
class GenericHolder<T> extends bases.Holder<T> {}
class Parenthesized extends (bases.Base) {}

function readBase(value: bases.Base): number { return value.read(); }
console.log(readBase(new Derived(4)));
console.log(new TextHolder({ text: "hello" }).text());
console.log(new GenericHolder<string>("world").read());
console.log(new GenericHolder<number>(7).read());
console.log(new Parenthesized(9).read());
