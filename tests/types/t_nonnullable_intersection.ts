type Present = (string | number | null | undefined) & {};
type Again = NonNullable<string | number | null | undefined>;
const text: Present = "present";
const number: Again = 7;
const reverse: {} & (string | undefined) = "reverse";
const repeated: {} & unknown & {} = 8;
class Entry { value: number = 3; }
function describe(value: NonNullable<unknown>): void { console.log(typeof value); }
describe("string");
describe(4);
describe(true);
describe([1, 2]);
describe(new Entry());
describe(8n);
describe(Symbol("key"));
const prefix = "closure";
describe((value: number): string => prefix + String(value));
console.log(text, number, reverse, repeated);
export {};
