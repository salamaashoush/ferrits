interface Value { value: number }
interface Extra { value: number; extra: number }
class Item { value: number = 42; extra: number = 7; read(): number { return this.value + this.extra; } }
class Other { value: number = 9; }
function erased(value: Value): unknown { return value; }
function narrow(value: Value): number {
  if (value instanceof Item) return value.read();
  return -1;
}
function make(): unknown { const item = new Item(); const extra: Extra = item; const value: Value = extra; return erased(value); }
const original = new Item();
const view: Value = original;
console.log(view === original, view instanceof Item, erased(view) instanceof Item, narrow(view));
console.log(narrow(new Other()), narrow({ value: 12 }));
const saved = make();
if (saved instanceof Item) { saved.value = 100; console.log(saved.read()); }

// Testing a view alone must arrange its descriptor, without another boxing use.
interface Named { name: string }
class NamedItem { name: string = "item"; rank: number = 3; }
function rank(value: Named): number {
  return value instanceof NamedItem ? value.rank : -1;
}
console.log(rank(new NamedItem()), rank({ name: "plain" }));

// Erasure retains the receiver after every view and creator has gone away.
function retained(): unknown {
  const item = new Item();
  const value: Value = item;
  return value;
}
const retainedValue = retained();
if (retainedValue instanceof Item) console.log(retainedValue.read());

// Class function fields use the same callable-data getter/setter adapters.
interface Callback { call: (n: number) => number }
class CallbackItem { call: (n: number) => number = n => n + 1; }
const callbackItem = new CallbackItem();
const callbackView: Callback = callbackItem;
const detached = callbackView.call;
callbackView.call = n => n + 2;
console.log(detached(40), callbackItem.call(40), callbackView.call(40));
const callbackValue: unknown = callbackView;
console.log(callbackValue instanceof CallbackItem);

function storedViews(): Value[] {
  const extra: Extra = new Item();
  const value: Value = extra;
  return [value];
}
const storedView: unknown = storedViews()[0]!;
if (storedView instanceof Item) console.log(storedView.read());
