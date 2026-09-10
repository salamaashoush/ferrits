const tag: unique symbol = Symbol.for("mixed-index");
interface Entries {
  readonly [tag]: typeof tag;
  readonly [key: string]: string;
}
const source: { [tag]: typeof tag; accept: string } = { [tag]: tag, accept: "application/json" };
const entries: Entries = source;
function read(value: Entries, key: string): string | undefined {
  return value[key];
}
console.log(read(entries, "accept"), read(entries, "missing"), entries[tag] === tag);
source.accept = "text/plain";
console.log(read(entries, "accept"));

interface Extended extends Entries { readonly required: string }
const extended: Extended = { [tag]: tag, required: "present", extra: "inherited" };
function readExtended(value: Extended, key: string): string | undefined { return value[key]; }
console.log(readExtended(extended, "extra"), extended.required);

interface Values<T> {
  readonly [tag]: typeof tag;
  readonly [key: string]: T;
}
interface Numbers extends Values<number> {}
const numbers: Numbers = { [tag]: tag, fraction: 1.75 };
function readNumber(value: Numbers, key: string): number | undefined { return value[key]; }
console.log(readNumber(numbers, "fraction"), readNumber(numbers, "missing"));

type NamedValues<T> = { readonly [tag]: typeof tag; readonly [key: string]: T };
const named: NamedValues<boolean> = { [tag]: tag, enabled: false };
function readNamed(value: NamedValues<boolean>, key: string): boolean | undefined { return value[key]; }
console.log(readNamed(named, "enabled"), readNamed(named, "missing"));

type Keys = keyof Entries;
const stringKey: Keys = "accept";
const numericKey: Keys = 42;
const symbolKey: Keys = tag;
console.log(stringKey === "accept", numericKey === 42, symbolKey === tag);

const numericEntries: Entries = { [tag]: tag, 42: "answer", 1.75: "fraction", 1e21: "large", 1e-7: "small" };
function numericRead(value: Entries, key: number): string | undefined { return value[key]; }
console.log(numericRead(numericEntries, 42), numericRead(numericEntries, 1.75), numericRead(numericEntries, 0));
console.log(numericRead(numericEntries, 1e21), numericRead(numericEntries, 1e-7));

interface RecordBase extends Record<string, number> { readonly fixed: number }
const recordBase: RecordBase = { fixed: 2.5, extra: 3.75 };
function readBase(value: RecordBase, key: string): number | undefined { return value[key]; }
console.log(recordBase.fixed, readBase(recordBase, "extra"));

interface Tagged { readonly [tag]: typeof tag }
interface TaggedValues<T> extends Tagged { readonly [key: string]: T }
const tagged: TaggedValues<string> = { [tag]: tag, extra: "generic base" };
function readTagged(value: TaggedValues<string>, key: string): string | undefined { return value[key]; }
console.log(tagged[tag] === tag, readTagged(tagged, "extra"));

function choose(value: Entries): Entries;
function choose(value: Numbers): Numbers;
function choose(value: Entries | Numbers): Entries | Numbers { return value; }
console.log(choose(entries)[tag] === tag, choose(numbers)[tag] === tag);
