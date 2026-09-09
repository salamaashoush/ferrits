type Ref = { key: string };
type Wide = { key: string; note?: string };
function attach(ref: Ref): void { (ref as any).make = () => 42; }
function read(ref: Ref): unknown { return (ref as any).make; }
function make(label: string): () => string { return () => label; }
const fn = make("captured");
const wide = fn as any as Wide;
wide.key = "service";
const view: Ref = wide;
attach(view);
console.log((read(view) as () => number)(), fn(), (wide as any).make === (view as any).make);
const otherFn = make("other");
const second = otherFn as any as Wide;
second.key = "second";
let selected: Ref = view;
(selected as any)[(selected = second, "extra")] = "owned";
console.log((view as any).extra, (second as any).extra, fn(), otherFn());
let order = "";
function absent(): Ref | undefined { return undefined; }
function nil(): Ref | null { return null; }
function key(): "extra" { order += "k"; return "extra"; }
try { (absent() as any)[key()] = (order += "v", 1); }
catch (error) { console.log((error as Error).name, order); }
order = "";
console.log((absent() as any)?.[key()], order);
try { console.log((nil() as any).extra); }
catch (error) { console.log((error as Error).name); }
