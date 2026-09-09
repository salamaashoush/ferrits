function key() {}
const alias = key;
(key as any).make = 42;
console.log((alias as any).make, (alias as any).missing);
(alias as any).make = "updated";
console.log((key as any).make);
let order = "";
function receiver(): typeof key { order += "o"; return key; }
function property(): "make" { order += "k"; return "make"; }
function value(): number { order += "v"; return 17; }
(receiver() as any)[property()] = value();
console.log(order, (alias as any).make);
order = "";
console.log((receiver() as any)[property()], order);
function throwingKey(): "make" { throw new Error("key"); }
try { (key as any)[throwingKey()] = value(); } catch { console.log("caught", order); }
console.log((alias as any).make);
function make() { const fn = () => 1; (fn as any).data = "owned"; return fn; }
const owned = make();
console.log(owned(), (owned as any).data);
const typed = key as any as typeof key & { make: number };
typed["make"] = 23;
console.log(typed.make, (alias as any).make);
function absent(): (() => void) | undefined { return undefined; }
try { console.log((absent() as any).make); } catch { console.log("missing receiver"); }
order = "";
console.log((absent() as any)?.[property()], order);
console.log((key as any)?.make);

function first() {}
function second() {}
let selected = first;
(selected as any).make = (selected = second, 99);
console.log((first as any).make, (second as any).make);
selected = first;
console.log((selected as any)[(selected = second, "make") as "make"]);
let values = [11];
console.log(values[(values = [22], 0)]);
function makeCycle(n: number) {
  const fn = () => n;
  (fn as any).self = fn;
  const read = (fn as any).self as () => number;
  console.log(read());
}
makeCycle(7);
try { (absent() as any).make = 1; } catch { console.log("missing write receiver"); }
